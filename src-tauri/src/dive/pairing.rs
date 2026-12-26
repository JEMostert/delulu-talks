//! Only assist the local server identified by T3's runtime. Neither the
//! one-time credential nor the bearer token crosses the webview boundary.
use super::*;
use delulu_dive::Fault;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    time::timeout,
};
use uuid::Uuid;

const COPY: &str = "/usr/bin/wl-copy";
const KEYRING: &str = "/usr/bin/secret-tool";
const MANUAL: &str = "Could not prepare a code. Open T3 Code, then retry or use manual sign-in.";

const SCOPES: [&str; 4] = [
    "orchestration:read",
    "orchestration:operate",
    // T3 lets only a code that holds these two approve Full access.
    "settings:write",
    "source-control:write",
];

const RESTART: &str = "T3 Code was updated while open. Quit and reopen T3 Code, then try again.";

struct Local {
    pid: u32,
    previous: bool,
    bundle: Option<RunningBundle>,
    directory: PathBuf,
    executable: PathBuf,
    environment: String,
}

fn local(url: &str) -> Option<Local> {
    let runtime = delulu_dive::runtime()?;
    if runtime.endpoint != url || !cfg!(target_os = "linux") {
        return None;
    }
    let exe = std::fs::read_link(format!("/proc/{}/exe", runtime.pid?)).ok()?;
    let path = exe.to_str()?;
    // The running Electron executable can be unlinked during a package update.
    let executable = PathBuf::from(path.strip_suffix(" (deleted)").unwrap_or(path));
    if !matches!(
        executable.to_str()?,
        "/opt/t3code-nightly-bin/t3code" | "/opt/t3code-bin/t3code"
    ) || !executable.is_file()
        || !executable.parent()?.join("resources/app.asar").is_file()
    {
        return None;
    }
    let environment =
        std::fs::read_to_string(runtime.directory.join("userdata/environment-id")).ok()?;
    Some(Local {
        pid: runtime.pid?,
        previous: path.ends_with(" (deleted)"),
        bundle: None,
        directory: runtime.directory,
        executable,
        environment: Uuid::parse_str(environment.trim()).ok()?.to_string(),
    })
}

// A package upgrade can replace T3's CLI while the running server still
// owns the old database schema. Only use that server's original, root-owned
// app archive. Pin the opened file for both creation and revocation.
struct RunningBundle {
    dir: tempfile::TempDir,
    _archive: std::fs::File,
}

impl Local {
    fn running_bundle(&self) -> Option<RunningBundle> {
        use std::os::{
            fd::AsRawFd,
            unix::fs::{symlink, MetadataExt},
        };
        let archive = self.executable.parent()?.join("resources/app.asar");
        let expected = format!("{} (deleted)", archive.display());
        let files = std::fs::read_dir(format!("/proc/{}/fd", self.pid)).ok()?;
        for entry in files.flatten() {
            if std::fs::read_link(entry.path()).ok().as_deref() != Some(Path::new(&expected)) {
                continue;
            }
            let file = std::fs::File::open(entry.path()).ok()?;
            let metadata = file.metadata().ok()?;
            let pinned = format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
            if !metadata.is_file()
                || metadata.uid() != 0
                || metadata.mode() & 0o022 != 0
                || std::fs::read_link(&pinned).ok()? != Path::new(&expected)
            {
                return None;
            }
            let dir = tempfile::tempdir().ok()?;
            symlink(pinned, dir.path().join("app.asar")).ok()?;
            symlink(
                archive.with_extension("asar.unpacked"),
                dir.path().join("app.asar.unpacked"),
            )
            .ok()?;
            return Some(RunningBundle {
                dir,
                _archive: file,
            });
        }
        None
    }

    fn cli(&self, op: &str) -> Command {
        let mut cmd = Command::new(&self.executable);
        let resources = if let Some(bundle) = &self.bundle {
            cmd.args(["--preserve-symlinks-main", "--preserve-symlinks"]);
            bundle.dir.path().to_path_buf()
        } else {
            self.executable.parent().unwrap().join("resources")
        };
        cmd.env("ELECTRON_RUN_AS_NODE", "1")
            .env("T3CODE_HOME", &self.directory)
            .arg(resources.join("app.asar/apps/server/dist/bin.mjs"))
            .args(["auth", "pairing", op, "--base-dir"])
            .arg(&self.directory)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd
    }
}

/// The one-time code while its approval is pending. It stays in this process.
/// The window only learns whether the code is still on the clipboard.
pub(super) struct Code {
    credential: String,
    link: String,
    clipboard: Mutex<Option<Child>>,
}

impl Code {
    fn clipboard(&self) -> MutexGuard<'_, Option<Child>> {
        self.clipboard.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn status(&self) -> Option<&'static str> {
        // wl-copy exits as soon as another app takes the clipboard.
        match self.clipboard().as_mut()?.try_wait() {
            Ok(None) => Some("copied"),
            _ => Some("replaced"),
        }
    }
}

struct Pairing {
    server: Local,
    id: String,
    code: Option<Arc<Code>>,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        // Release only our selection. Never clear a newer copy from another app.
        if let Some(code) = &self.code {
            code.clipboard().take();
        }
        let mut cmd = self.server.cli("revoke");
        cmd.arg(&self.id).stdout(Stdio::null());
        let bundle = self.server.bundle.take();
        tokio::spawn(async move {
            let _bundle = bundle;
            let _ = timeout(Duration::from_secs(8), cmd.status()).await;
        });
    }
}

async fn clip(credential: &str) -> Result<Child> {
    let mut child = Command::new(COPY)
        .args(["--sensitive", "--foreground", "--type", "text/plain"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| MANUAL)?;
    child
        .stdin
        .take()
        .ok_or(MANUAL)?
        .write_all(credential.as_bytes())
        .await
        .map_err(|_| MANUAL)?;
    sleep(Duration::from_millis(120)).await;
    if child.try_wait().map_err(|_| MANUAL)?.is_some() {
        return Err("Could not copy the code. Try again, or use manual sign-in.".into());
    }
    Ok(child)
}

fn waiting(d: &Dive) -> Result<Arc<Code>> {
    d.lock()
        .code
        .clone()
        .ok_or_else(|| "That code is no longer valid. Connect again for a new one.".into())
}

pub(super) async fn recopy(d: &Dive) -> Result<()> {
    let code = waiting(d)?;
    let child = clip(&code.credential).await?;
    // The approval can finish in the meantime. Its code must not come back.
    if let Some(current) = code.clipboard().as_mut() {
        *current = child;
    }
    Ok(())
}

pub(super) fn reopen(d: &Dive) -> Result<()> {
    open(&waiting(d)?.link)
}

fn open(link: &str) -> Result<()> {
    tauri_plugin_opener::open_url(link, None::<&str>)
        .map_err(|_| "Could not open T3 authorization in the browser.".into())
}

async fn copy_code(url: &str, link: &str) -> Result<Pairing> {
    let mut server = local(url).ok_or(MANUAL)?;
    if server.previous {
        server.bundle = Some(server.running_bundle().ok_or(RESTART)?);
    }
    let output = timeout(
        Duration::from_secs(10),
        server
            .cli("create")
            .stderr(Stdio::piped())
            .args(SCOPES.iter().flat_map(|scope| ["--scope", scope]))
            .args(["--label", "Delulu", "--ttl", "5m", "--json"])
            .output(),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .ok_or(MANUAL)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        if server.previous
            || detail.contains("ServerOwnsDatabaseError")
            || detail.contains("database schema")
        {
            return Err(RESTART.into());
        }
        return Err(MANUAL.into());
    }
    #[derive(Deserialize)]
    struct Issued {
        id: String,
        credential: String,
        scopes: Vec<String>,
    }
    let code: Issued = serde_json::from_slice(&output.stdout).map_err(|_| MANUAL)?;
    let mut pairing = Pairing {
        server,
        id: code.id,
        code: None,
    };
    if code.credential.is_empty()
        || code.scopes.len() != SCOPES.len()
        || !SCOPES
            .iter()
            .all(|scope| code.scopes.iter().any(|s| s == scope))
    {
        return Err(MANUAL.into());
    }
    let child = clip(&code.credential).await?;
    pairing.code = Some(Arc::new(Code {
        credential: code.credential,
        link: link.into(),
        clipboard: Mutex::new(Some(child)),
    }));
    Ok(pairing)
}

// The preferences file binds a random keyring entry to a particular T3
// installation and endpoint. It never contains an OAuth credential.
#[derive(Clone, Deserialize, Serialize)]
struct Binding {
    endpoint: String,
    environment: String,
    id: Uuid,
}

fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("delulu-talks/dive-connection.json"))
}

impl Binding {
    fn read() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path()?).ok()?).ok()
    }
    fn matches(&self, url: &str, server: &Local) -> bool {
        self.endpoint == url && self.environment == server.environment
    }
    fn publish(&self) -> Option<()> {
        let dest = path()?;
        let dir = dest.parent()?;
        std::fs::create_dir_all(dir).ok()?;
        let file = tempfile::NamedTempFile::new_in(dir).ok()?;
        serde_json::to_writer(&file, self).ok()?;
        file.persist(dest).ok()?;
        Some(())
    }
    async fn secret(&self, op: &str, input: Option<&str>) -> Option<String> {
        let mut cmd = Command::new(KEYRING);
        if op == "store" {
            cmd.args(["store", "--label=Delulu Dive · T3 Code"]);
        } else {
            cmd.arg(op);
        }
        let mut child = cmd
            .args([
                "application",
                "delulu-dive",
                "connection",
                &self.id.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        if let Some(token) = input {
            child.stdin.take()?.write_all(token.as_bytes()).await.ok()?;
        }
        let out = timeout(Duration::from_secs(8), child.wait_with_output())
            .await
            .ok()?
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    fn clear(self) {
        tokio::spawn(async move {
            self.secret("clear", None).await;
        });
    }
}

pub(super) fn forget() -> Result<()> {
    if let Some(binding) = Binding::read() {
        std::fs::remove_file(path().unwrap())
            .map_err(|_| "Could not remove the saved connection.")?;
        binding.clear();
    }
    Ok(())
}

/// T3's ID for the server at this address, as used in its thread links.
pub(super) fn environment(url: &str) -> Option<String> {
    Some(local(url)?.environment)
}

pub(super) fn discover(d: &Dive) {
    let url = delulu_dive::discover().unwrap_or_default();
    let mut s = d.lock();
    s.view.running = !url.is_empty();
    if s.auth.is_some() || s.t3.is_some() {
        return;
    }
    let server = local(&url);
    s.view.endpoint = url.clone();
    s.view.assisted = server.is_some()
        && Path::new(COPY).is_file()
        && std::env::var_os("WAYLAND_DISPLAY").is_some();
    s.view.keyring = server.is_some() && Path::new(KEYRING).is_file();
    let saved = Binding::read();
    s.view.saved = saved.is_some();
    s.view.remembered = saved
        .as_ref()
        .zip(server.as_ref())
        .is_some_and(|(b, l)| b.matches(&url, l));
    // T3 may still be starting. Keep trying quietly while it is.
    let again = s.retry_at.is_some_and(|t| Instant::now() >= t);
    if s.view.remembered && (!s.tried_restore || again) {
        begin(d, &mut s, url, false, true, saved);
    }
}

pub(super) fn connect(d: &Dive, url: String, assisted: bool, remember: bool) -> Result<()> {
    let mut s = d.lock();
    if s.t3.is_some() || s.auth.is_some() {
        return Err("Disconnect before connecting again.".into());
    }
    let url = delulu_dive::local_endpoint(&url)?;
    if (assisted || remember) && local(&url).is_none() {
        return Err("T3 Code changed. Reopen Connect T3 to try again.".into());
    }
    begin(d, &mut s, url, assisted, remember, None);
    Ok(())
}

fn current(s: &State) -> bool {
    s.auth
        .as_ref()
        .is_some_and(|handle| handle.id() == tokio::task::id())
}

// An interrupted sign-in must not leave a usable token in the keyring.
#[derive(Default)]
struct Pending {
    binding: Option<Binding>,
    client: Option<Arc<Client>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(b) = self.binding.take() {
            b.clear();
        }
        if let Some(client) = self.client.take() {
            tokio::spawn(async move {
                client.revoke().await;
            });
        }
    }
}

fn begin(
    d: &Dive,
    s: &mut State,
    url: String,
    assisted: bool,
    remember: bool,
    saved: Option<Binding>,
) {
    s.tried_restore = true;
    s.retry_at = None;
    s.code = None;
    s.view.error.clear();
    s.view.endpoint = url.clone();
    s.view.connecting = true;
    s.view.restoring = saved.is_some();
    s.approval_started = None;
    let d = d.clone();
    s.auth = Some(
        tokio::spawn(async move {
            let mut pending = Pending::default();
            let result = async {
                let client = if let Some(binding) = &saved {
                    let token = binding
                        .secret("lookup", None)
                        .await
                        .filter(|s| !s.is_empty())
                        .ok_or("Unlock your keyring and retry, or sign in again.")?;
                    if !local(&url).is_some_and(|l| binding.matches(&url, &l)) {
                        return Err(MANUAL.to_string());
                    }
                    delulu_dive::resume(&url, token).await?
                } else {
                    delulu_dive::connect_with(&url, |link| {
                        let (url, d) = (&url, &d);
                        async move {
                            let guard = if assisted {
                                Some(copy_code(url, &link).await?)
                            } else {
                                None
                            };
                            {
                                let mut state = d.lock();
                                if !current(&state) {
                                    return Err("Connection cancelled.".into());
                                }
                                state.approval_started = Some(Instant::now());
                                state.code = guard.as_ref().and_then(|g| g.code.clone());
                            }
                            open(&link)?;
                            Ok(guard)
                        }
                    })
                    .await?
                };
                let client = Arc::new(client);
                if saved.is_none() {
                    pending.client = Some(client.clone());
                }
                let (providers, full) = client.catalog().await?;
                if !full {
                    // An older sign-in with less access. Replace it.
                    pending.client = Some(client);
                    return Err(delulu_dive::ACCESS.into());
                }
                if providers.is_empty() {
                    return Err(
                        "No models available. Enable a provider in T3 and reconnect.".into(),
                    );
                }
                let profile = threads::load(&url, &providers);
                let mut binding = saved;
                if remember && binding.is_none() {
                    if let Some(server) = local(&url) {
                        let b = Binding {
                            endpoint: url,
                            environment: server.environment,
                            id: Uuid::new_v4(),
                        };
                        pending.binding = Some(b.clone());
                        if b.secret("store", Some(client.token())).await.is_some() {
                            binding = Some(b);
                        }
                    }
                }
                Ok((client, providers, profile, binding))
            }
            .await;
            let mut s = d.lock();
            if !current(&s) {
                return;
            }
            s.auth = None;
            s.view.connecting = false;
            s.approval_started = None;
            s.code = None;
            let restored = std::mem::take(&mut s.view.restoring);
            match result {
                Ok((client, providers, profile, binding)) => {
                    // The new sign-in worked, so the one it replaces can go.
                    if !restored {
                        let _ = forget();
                    }
                    s.view.remembered = binding.is_some_and(|b| {
                        if restored || b.publish().is_some() {
                            pending.binding = None;
                            true
                        } else {
                            false
                        }
                    });
                    s.view.saved = s.view.remembered;
                    s.view.providers = providers;
                    s.view.profile = profile;
                    pending.client = None;
                    s.t3 = Some(client);
                    s.view.t3 = true;
                }
                Err(e) if restored && e == Fault::Offline.to_string() => {
                    s.retry_at = Some(Instant::now() + Duration::from_secs(5));
                }
                Err(e) => {
                    // Neither can work again, so do not offer to retry them.
                    if restored && (e == delulu_dive::ACCESS || e == Fault::Auth.to_string()) {
                        let _ = forget();
                        s.view.remembered = false;
                        s.view.saved = false;
                    }
                    s.view.error = e
                }
            }
        })
        .abort_handle(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sign_in_is_bound_to_both_server_and_local_address() {
        let binding = Binding {
            endpoint: "http://127.0.0.1:3773/mcp".into(),
            environment: Uuid::new_v4().to_string(),
            id: Uuid::new_v4(),
        };
        let mut server = Local {
            pid: 0,
            previous: false,
            bundle: None,
            directory: PathBuf::new(),
            executable: PathBuf::new(),
            environment: binding.environment.clone(),
        };
        assert!(binding.matches(&binding.endpoint, &server));
        assert!(!binding.matches("http://127.0.0.1:3774/mcp", &server));
        server.environment = Uuid::new_v4().to_string();
        assert!(!binding.matches(&binding.endpoint, &server));
    }

    #[tokio::test]
    async fn a_code_never_returns_to_the_clipboard_after_the_sign_in() {
        let d = Dive::default();
        assert!(recopy(&d).await.unwrap_err().contains("no longer valid"));
        let code = Arc::new(Code {
            credential: String::new(),
            link: String::new(),
            clipboard: Mutex::new(None),
        });
        assert_eq!(code.status(), None);
        d.lock().code = Some(code);
        d.lock().reset();
        assert!(reopen(&d).is_err());
    }
}
