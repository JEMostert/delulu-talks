//! Navigation the user asked for: switch windows, launch an app, open a link.
//! It uses Niri's own actions and the desktop's file and link handlers. Nothing
//! here sends a key, click or pointer motion to an app. Each call reports the
//! window that ended up focused, so a caller never has to assume success.

use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const T3: &str = "com.t3tools.T3Code";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Open {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct App {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    class: String,
}

type Result<T> = std::result::Result<T, String>;

pub(crate) fn ask(request: &Value) -> Result<Value> {
    const NO: &str = "Desktop control needs a running Niri session.";
    let path = std::env::var_os("NIRI_SOCKET").ok_or(NO)?;
    let mut socket = UnixStream::connect(path).map_err(|_| NO)?;
    let wait = Some(Duration::from_secs(3));
    let _ = socket.set_read_timeout(wait);
    let _ = socket.set_write_timeout(wait);
    socket
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|_| NO)?;
    let mut line = String::new();
    BufReader::new(socket.take(4 << 20))
        .read_line(&mut line)
        .map_err(|_| "Niri did not answer.")?;
    let mut reply: Value = serde_json::from_str(&line).map_err(|_| "Niri did not answer.")?;
    match reply["Err"].as_str() {
        Some(why) => Err(format!("Niri declined: {why}")),
        None => Ok(reply["Ok"].take()),
    }
}

fn open(v: &Value) -> Option<Open> {
    Some(Open {
        id: v["id"].as_u64()?,
        app: v["app_id"].as_str().unwrap_or_default().into(),
        title: v["title"].as_str().unwrap_or_default().into(),
        focused: v["is_focused"] == true,
    })
}

pub fn windows() -> Result<Vec<Open>> {
    Ok(ask(&json!("Windows"))?["Windows"]
        .as_array()
        .ok_or("Niri did not list its windows.")?
        .iter()
        .filter_map(open)
        .collect())
}

/// Poll until a window that satisfies `want` has the focus.
fn settle(wait: Duration, want: impl Fn(&Open) -> bool) -> Result<Option<Open>> {
    let deadline = Instant::now() + wait;
    loop {
        let now = windows()?.into_iter().find(|w| w.focused);
        if now.as_ref().is_some_and(&want) {
            return Ok(now);
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

pub fn focus(id: u64) -> Result<Open> {
    ask(&json!({"Action":{"FocusWindow":{"id":id}}}))?;
    settle(Duration::from_secs(1), |w| w.id == id)?
        .ok_or_else(|| "That window is no longer open.".into())
}

/// Niri starts the process, so it outlives the agent that asked for it.
fn spawn(command: &[&str]) -> Result<()> {
    ask(&json!({"Action":{"Spawn":{"command":command}}})).map(drop)
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix('='))
        .map(str::trim)
}

fn entry(path: &Path, text: &str) -> Option<App> {
    let hidden = |key| field(text, key) == Some("true");
    if hidden("NoDisplay") || hidden("Hidden") || field(text, "Type") != Some("Application") {
        return None;
    }
    Some(App {
        id: path.file_stem()?.to_str()?.into(),
        name: field(text, "Name")?.into(),
        path: path.into(),
        class: field(text, "StartupWMClass").unwrap_or_default().into(),
    })
}

/// Visible installed apps. An entry in the user's own directory wins.
pub fn apps() -> Vec<App> {
    let var = |key| std::env::var(key).ok().filter(|v: &String| !v.is_empty());
    let home = var("XDG_DATA_HOME")
        .or_else(|| Some(var("HOME")? + "/.local/share"))
        .unwrap_or_default();
    let shared = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for dir in std::iter::once(home.as_str()).chain(shared.split(':')) {
        let Ok(files) = std::fs::read_dir(Path::new(dir).join("applications")) else {
            continue;
        };
        for path in files.flatten().map(|f| f.path()) {
            if path.extension().is_none_or(|e| e != "desktop")
                || !seen.insert(path.file_name().map(|n| n.to_owned()))
            {
                continue;
            }
            found.extend(
                std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|t| entry(&path, &t)),
            );
        }
    }
    found.sort_by_key(|a| a.name.to_lowercase());
    found
}

fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 0 is no match. An exact name beats a prefix, which beats a mention.
fn score(name: &str, text: &str) -> u8 {
    let (name, text) = (plain(name), plain(text));
    if name.is_empty() || text.is_empty() {
        0
    } else if name == text {
        4
    } else if text.starts_with(&name) {
        3
    } else if text.contains(&name) {
        2
    } else {
        0
    }
}

pub fn matching(name: &str) -> Vec<App> {
    let rank = |a: &App| score(name, &a.name).max(score(name, a.id.rsplit('.').next().unwrap()));
    let mut found: Vec<_> = apps().into_iter().filter(|a| rank(a) > 0).collect();
    found.sort_by_key(|a| (std::cmp::Reverse(rank(a)), a.name.len()));
    found
}

fn best(name: &str, windows: &[Open], app: Option<&App>) -> Option<Open> {
    let rank = |w: &Open| {
        let installed = app.is_some_and(|a| {
            plain(&w.app) == plain(&a.id) || (!a.class.is_empty() && w.app == a.class)
        });
        // The app itself beats a page or document that only mentions the name.
        let id = score(name, w.app.rsplit('.').next().unwrap()).max(score(name, &w.app));
        (u8::from(installed) * 9)
            .max(id * 2)
            .max(score(name, &w.title))
    };
    windows
        .iter()
        .filter(|w| rank(w) > 0)
        .max_by_key(|w| (rank(w), !w.focused, w.id))
        .cloned()
}

/// Switch to an open window by app or title, or launch the app.
pub fn go(name: &str) -> Result<Value> {
    let app = matching(name).into_iter().next();
    let before = windows()?;
    if let Some(window) = best(name, &before, app.as_ref()) {
        return Ok(json!({"switched":focus(window.id)?}));
    }
    let app = app.ok_or_else(|| format!("No open window or installed app matches “{name}”."))?;
    let path = app.path.to_str().ok_or("Unreadable app entry.")?;
    spawn(&["gio", "launch", path])?;
    let window = settle(Duration::from_secs(8), |w| {
        before.iter().all(|old| old.id != w.id)
            && best(name, std::slice::from_ref(w), Some(&app)).is_some()
    })?;
    Ok(match window {
        Some(window) => json!({"launched":app.name,"window":window}),
        None => json!({"launched":app.name,"window":null,
            "note":"The app was started but has not opened a focused window yet."}),
    })
}

fn segment(text: &str) -> Option<String> {
    let mut out = String::new();
    if text.is_empty() || text.len() > 512 || matches!(text, "." | "..") {
        return None;
    }
    for b in text.bytes() {
        // An app.t3.codes link arrives encoded. Leave its escapes alone.
        if b.is_ascii_alphanumeric() || b"-._~:%".contains(&b) {
            out.push(b.into());
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Some(out)
}

/// Any form of T3 thread link, as the one that the desktop app opens.
pub fn thread_link(link: &str) -> Option<String> {
    let link = link.trim();
    // A Markdown link, as T3's tools return it: [title](url)
    let link = link
        .rsplit_once("](")
        .and_then(|(_, url)| url.strip_suffix(')'))
        .unwrap_or(link);
    let rest = ["t3code://threads/", "t3-thread://v2/"]
        .iter()
        .find_map(|p| link.strip_prefix(p))
        .or_else(|| {
            let url = link.strip_prefix("https://app.t3.codes/").or_else(|| {
                let local = link.strip_prefix("http://")?;
                let (host, path) = local.split_once('/')?;
                ["127.0.0.1:", "localhost:"]
                    .iter()
                    .any(|h| host.starts_with(h))
                    .then_some(path)
            })?;
            url.strip_prefix("threads/")
        })?;
    let (environment, thread) = rest.split(['?', '#']).next()?.split_once('/')?;
    Some(format!(
        "t3code://threads/{}/{}",
        segment(environment)?,
        segment(thread.trim_end_matches('/'))?
    ))
}

pub fn thread(link: &str) -> Result<Value> {
    let link = thread_link(link).ok_or("Pass the link of a T3 Code thread.")?;
    let before = windows()?
        .into_iter()
        .find(|w| w.app == T3)
        .map(|w| w.title);
    spawn(&["xdg-open", &link])?;
    // The title follows the thread. It stays the same if it was already open.
    let changed = settle(Duration::from_millis(1500), |w| {
        w.app == T3 && Some(&w.title) != before.as_ref()
    })?;
    let window = match changed {
        Some(window) => Some(window),
        None => settle(Duration::from_secs(6), |w| w.app == T3)?,
    };
    window
        .map(|w| json!({"requested":link,"window":w,"note":"T3 is focused. Check the title before claiming the requested thread opened."}))
        .ok_or_else(|| "T3 Code did not come to the front.".into())
}

/// A web address or something that already exists on this computer.
fn target(text: &str) -> Option<String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return (!text.contains(char::is_whitespace)).then(|| text.into());
    }
    let path = match text.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None => PathBuf::from(text),
    };
    if path.is_absolute() {
        let path = path.canonicalize().ok()?;
        // Opening a launcher or a program would run it.
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = path.metadata().ok()?;
            if !meta.is_file() && !meta.is_dir() {
                return None;
            }
            if meta.is_file()
                && (meta.permissions().mode() & 0o111 != 0
                    || path.extension().is_some_and(|e| e == "desktop"))
            {
                return None;
            }
        }
        return path.to_str().map(str::to_string);
    }
    let host = text.split('/').next()?;
    (host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || ".-:".contains(c)))
    .then(|| format!("https://{text}"))
    .filter(|t| !t.contains(char::is_whitespace))
}

pub fn open_target(text: &str) -> Result<Value> {
    let target = target(text).ok_or(
        "Pass a web address, or a file or folder that exists. Programs are opened by name with go.",
    )?;
    let before = windows()?;
    spawn(&["xdg-open", &target])?;
    let window = settle(Duration::from_secs(4), |w| {
        before
            .iter()
            .all(|old| old.id != w.id || old.title != w.title)
    })?;
    Ok(json!({"requested":target,"window":window}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, app: &str, title: &str) -> Open {
        Open {
            id,
            app: app.into(),
            title: title.into(),
            focused: false,
        }
    }

    #[test]
    fn every_kind_of_thread_link_opens_the_same_thread() {
        let want = "t3code://threads/env-1/mcp:launch:ab";
        for link in [
            "t3-thread://v2/env-1/mcp:launch:ab",
            "[Delulu · (Niri)](t3-thread://v2/env-1/mcp:launch:ab)",
            "t3code://threads/env-1/mcp:launch:ab?x=1",
            "https://app.t3.codes/threads/env-1/mcp:launch:ab",
            "http://127.0.0.1:3773/threads/env-1/mcp:launch:ab",
        ] {
            assert_eq!(thread_link(link).as_deref(), Some(want), "{link}");
        }
        assert_eq!(
            thread_link("https://app.t3.codes/threads/e/mcp%3Aa").as_deref(),
            Some("t3code://threads/e/mcp%3Aa")
        );
        for bad in [
            "t3code://pair?pairingUrl=x",
            "https://example.com/threads/a/b",
            "http://10.0.0.1:3773/threads/a/b",
            "t3-thread://v2/only",
            "t3-thread://v2/../b",
            "https://app.t3.codes/new?prompt=x",
        ] {
            assert_eq!(thread_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_finds_the_app_before_a_page_about_it() {
        let open = [
            window(1, "vivaldi-stable", "Spotify – Wikipedia"),
            window(2, "spotify", "Some Song"),
            window(3, "com.t3tools.T3Code", "delulu / Niri"),
        ];
        assert_eq!(best("Spotify", &open, None).unwrap().id, 2);
        assert_eq!(best("T3 Code", &open, None).unwrap().id, 3);
        assert_eq!(best("wikipedia", &open, None).unwrap().id, 1);
        assert!(best("Blender", &open, None).is_none());
        assert!(best("…", &open, None).is_none());
    }

    #[test]
    fn hidden_entries_and_other_groups_are_not_apps() {
        let path = Path::new("/x/org.a.B.desktop");
        let text = "[Desktop Entry]\nType=Application\nName=Bee\nName[nl]=Bij\n[Desktop Action n]\nNoDisplay=true\n";
        let app = entry(path, text).unwrap();
        assert_eq!((app.id.as_str(), app.name.as_str()), ("org.a.B", "Bee"));
        let hidden = text.replace("Name=Bee", "Name=Bee\nNoDisplay=true");
        assert!(entry(path, &hidden).is_none());
    }

    #[test]
    fn opens_places_but_never_runs_programs_or_other_schemes() {
        assert_eq!(target("https://a.b/c").unwrap(), "https://a.b/c");
        assert_eq!(target("github.com/x").unwrap(), "https://github.com/x");
        assert!(target("/usr/share").is_some());
        for bad in [
            "/bin/sh",
            "/no/such/file",
            "javascript:alert(1)",
            "steam://run/1",
            "file:///bin/sh",
            "https://a b",
            "hello",
            "-x",
        ] {
            assert_eq!(target(bad), None, "{bad}");
        }
    }
}
