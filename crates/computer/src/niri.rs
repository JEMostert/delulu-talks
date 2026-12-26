use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use rustix::{
    event::{poll, PollFd, PollFlags},
    net::{
        self, sockopt::socket_peercred, AddressFamily, SocketAddrUnix, SocketFlags, SocketType,
        UCred,
    },
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    capture,
    gesture::{self, Gesture, NO_INPUT},
    Frame, Protocol, Snapshot, Window,
};

const IDLE: Duration = Duration::from_secs(15);
const STALE: &str = "The selected window changed or closed. Select it again.";
const UNAVAILABLE: &str = "Niri IPC unavailable. Open Computer in a running Niri session.";

#[derive(Clone, Default)]
pub(super) struct Observer(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    capture: Mutex<()>,
}

struct State {
    view: Snapshot,
    generation: u64,
    running: bool,
    last_request: Instant,
    peer: Option<UCred>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            view: Snapshot::offline(UNAVAILABLE, 0),
            generation: 0,
            running: false,
            last_request: Instant::now(),
            peer: None,
        }
    }
}

impl State {
    fn clear(&mut self, reason: &str) {
        self.generation += 1;
        self.running = false;
        self.peer = None;
        self.view = Snapshot::offline(reason, self.view.revision + 1);
    }

    fn selected(&self, token: &str) -> Result<(&Window, UCred), String> {
        if !self.view.connected || self.last_request.elapsed() >= IDLE {
            return Err(STALE.into());
        }
        let window = self
            .view
            .windows
            .iter()
            .find(|w| w.token == token)
            .ok_or(STALE)?;
        if !self.view.capture {
            return Err(
                "The session has no focused application or lacks Wayland window capture.".into(),
            );
        }
        Ok((window, self.peer.ok_or(STALE)?))
    }
}

impl Observer {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let Some(socket) = env::var_os("NIRI_SOCKET")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        else {
            return Snapshot::offline(UNAVAILABLE, 0);
        };
        self.observe(socket)
    }

    fn observe(&self, socket: PathBuf) -> Snapshot {
        let mut state = self.state();
        if state.running && state.last_request.elapsed() >= IDLE {
            state.clear(STALE);
        }
        state.last_request = Instant::now();
        if !state.running {
            let generation = state.generation;
            state.running = true;
            state.view.reason = "Connecting to Niri…".into();
            let this = self.clone();
            let spawn = std::thread::Builder::new()
                .name("computer-niri".into())
                .spawn(move || {
                    let _ = this.stream(&socket, generation);
                    let mut state = this.state();
                    if generation == state.generation {
                        state.clear(UNAVAILABLE);
                        this.0.ready.notify_all();
                    }
                });
            if spawn.is_err() {
                state.clear(UNAVAILABLE);
            }
            state = self
                .0
                .ready
                .wait_timeout_while(state, Duration::from_millis(250), |s| {
                    s.generation == generation && s.running && !s.view.connected
                })
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        state.view.clone()
    }

    pub(super) fn stop(&self) {
        self.state().clear("Observation stopped.");
        self.0.ready.notify_all();
    }

    pub(super) fn gesture(&self, token: &str, gesture: Gesture) -> Result<(), String> {
        let state = self.state();
        if state.last_request.elapsed() >= IDLE {
            return Err(STALE.into());
        }
        gesture::request(&state.view, token, gesture)
    }

    pub(super) fn capture(&self, token: &str) -> Result<Frame, String> {
        let _busy = self
            .0
            .capture
            .try_lock()
            .map_err(|_| "A preview is already in progress.")?;
        let (window, peer) = {
            let state = self.state();
            let (window, peer) = state.selected(token)?;
            (window.clone(), peer)
        };
        let current = || self.state().selected(token).is_ok();
        let frame = capture::read(&window, peer, &current).map_err(|err| err.to_string())?;
        self.state().selected(token)?;
        Ok(frame)
    }

    fn stream(&self, path: &Path, generation: u64) -> io::Result<()> {
        let mut socket = connect(path)?;
        let peer = socket_peercred(&socket)?;
        socket.set_read_timeout(Some(Duration::from_secs(1)))?;
        socket.set_write_timeout(Some(Duration::from_secs(1)))?;
        socket.write_all(b"\"Version\"\n\"EventStream\"\n")?;
        let mut stream = BufReader::new(socket);
        let mut buf = Vec::new();
        let reply: serde_json::Value = line(&mut stream, &mut buf)?;
        let version = reply["Ok"]["Version"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(invalid)?
            .to_owned();
        let reply: serde_json::Value = line(&mut stream, &mut buf)?;
        if reply["Ok"] != "Handled" {
            return Err(invalid());
        }
        let can_capture = capture::supported(peer);
        let started = Instant::now();
        loop {
            {
                let state = self.state();
                if state.generation != generation
                    || state.last_request.elapsed() >= IDLE
                    || Arc::strong_count(&self.0) == 1
                    || (!state.view.connected && started.elapsed() > Duration::from_secs(2))
                {
                    break;
                }
            }
            if stream.buffer().is_empty()
                && !readable(stream.get_ref(), Duration::from_millis(250))?
            {
                continue;
            }
            let event = line(&mut stream, &mut buf)?;
            let Some(event) = decode(event)? else {
                continue;
            };
            let mut state = self.state();
            if state.generation != generation {
                break;
            }
            apply(&mut state.view, event)?;
            state.peer = Some(peer);
            state.view.version = Some(version.clone());
            state.view.capture = can_capture && state.view.windows.iter().any(|w| w.focused);
            state.view.reason = NO_INPUT.into();
            self.0.ready.notify_all();
        }
        Ok(())
    }
}

/// Avoid blocking forever on a full Unix socket accept queue.
pub(super) fn connect(path: &Path) -> io::Result<UnixStream> {
    let fd = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    net::connect(&fd, &SocketAddrUnix::new(path)?)?;
    let socket = UnixStream::from(fd);
    if socket_peercred(&socket)?.uid != rustix::process::geteuid() {
        return Err(io::Error::other("Unexpected socket owner"));
    }
    socket.set_nonblocking(false)?;
    Ok(socket)
}

pub(super) fn readable(socket: &impl std::os::fd::AsFd, timeout: Duration) -> io::Result<bool> {
    let mut fds = [PollFd::new(socket, PollFlags::IN)];
    let timeout = timeout.try_into().map_err(|_| invalid())?;
    Ok(poll(&mut fds, Some(&timeout))? != 0)
}

fn invalid() -> io::Error {
    io::Error::other("Unexpected Niri IPC response")
}

fn line<T: serde::de::DeserializeOwned>(
    stream: &mut BufReader<UnixStream>,
    buf: &mut Vec<u8>,
) -> io::Result<T> {
    buf.clear();
    stream.take(4 * 1024 * 1024).read_until(b'\n', buf)?;
    if buf.last() != Some(&b'\n') {
        return Err(invalid());
    }
    serde_json::from_slice(buf).map_err(|_| invalid())
}

#[derive(Deserialize)]
struct Layout {
    window_size: (i32, i32),
}

#[derive(Deserialize)]
struct RawWindow {
    id: u64,
    title: Option<String>,
    app_id: Option<String>,
    pid: Option<i32>,
    workspace_id: Option<u64>,
    is_focused: bool,
    layout: Layout,
}

impl From<RawWindow> for Window {
    fn from(raw: RawWindow) -> Self {
        let exe = raw
            .pid
            .and_then(|pid| fs::read_link(format!("/proc/{pid}/exe")).ok());
        Self {
            id: raw.id.to_string(),
            token: Uuid::new_v4().to_string(),
            title: raw.title,
            app_id: raw.app_id,
            pid: raw.pid,
            workspace_id: raw.workspace_id.map(|id| id.to_string()),
            focused: raw.is_focused,
            width: raw.layout.window_size.0,
            height: raw.layout.window_size.1,
            protocol: classify(exe.as_deref()),
        }
    }
}

// Niri's pid is the creator of the Wayland connection. This is a label,
// never an identity suitable for authorizing input or a client-wide lease.
fn classify(exe: Option<&Path>) -> Protocol {
    match exe.and_then(Path::file_name).and_then(|s| s.to_str()) {
        Some("xwayland-satellite" | "Xwayland") => Protocol::Xwayland,
        Some(exe) if !exe.ends_with(" (deleted)") => Protocol::Wayland,
        _ => Protocol::Unknown,
    }
}

#[derive(Deserialize)]
enum Event {
    WindowsChanged { windows: Vec<RawWindow> },
    WindowOpenedOrChanged { window: RawWindow },
    WindowClosed { id: u64 },
    WindowFocusChanged { id: Option<u64> },
    WindowLayoutsChanged { changes: Vec<(u64, Layout)> },
}

// Niri adds events across patch releases. Unrelated event payloads may be
// arbitrary JSON, but malformed events that change window state fail closed.
fn decode(value: serde_json::Value) -> io::Result<Option<Event>> {
    let events = value
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or_else(invalid)?;
    match events.keys().next().unwrap().as_str() {
        "WindowsChanged"
        | "WindowOpenedOrChanged"
        | "WindowClosed"
        | "WindowFocusChanged"
        | "WindowLayoutsChanged" => serde_json::from_value(value)
            .map(Some)
            .map_err(|_| invalid()),
        _ => Ok(None),
    }
}

fn apply(view: &mut Snapshot, event: Event) -> io::Result<()> {
    let windows = &mut view.windows;
    match event {
        Event::WindowsChanged { windows: raw } => {
            let mut ids = std::collections::HashSet::new();
            if raw.len() > 1024 || raw.iter().any(|w| !ids.insert(w.id)) {
                return Err(invalid());
            }
            *windows = raw.into_iter().map(Window::from).collect();
            view.connected = true;
        }
        _ if !view.connected => return Err(invalid()),
        Event::WindowOpenedOrChanged { window } => {
            let next = Window::from(window);
            if next.focused {
                for w in &mut *windows {
                    w.focused = false;
                }
            }
            if let Some(old) = windows.iter_mut().find(|w| w.id == next.id) {
                *old = next;
            } else {
                windows.push(next);
            }
        }
        Event::WindowClosed { id } => {
            let id = id.to_string();
            windows.retain(|w| w.id != id);
        }
        Event::WindowFocusChanged { id } => {
            let id = id.map(|id| id.to_string());
            for w in &mut *windows {
                w.focused = Some(&w.id) == id.as_ref();
                if id.is_none() {
                    w.token = Uuid::new_v4().to_string();
                }
            }
        }
        Event::WindowLayoutsChanged { changes } => {
            for (id, layout) in changes {
                let id = id.to_string();
                let w = windows
                    .iter_mut()
                    .find(|w| w.id == id)
                    .ok_or_else(invalid)?;
                if (w.width, w.height) != layout.window_size {
                    (w.width, w.height) = layout.window_size;
                    w.token = Uuid::new_v4().to_string();
                }
            }
        }
    }
    // Bound the entire view even if a series of small events adds windows
    // forever. Leave room for escaped strings in the daemon's 4 MiB frame.
    if windows.len() > 1024
        || windows
            .iter()
            .map(|w| {
                w.title.as_ref().map_or(0, String::len) + w.app_id.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
            > 512 * 1024
        || windows.iter().filter(|w| w.focused).count() > 1
    {
        return Err(invalid());
    }
    view.revision += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{os::unix::net::UnixListener, sync::mpsc};

    fn event(view: &mut Snapshot, json: serde_json::Value) {
        apply(view, decode(json).unwrap().unwrap()).unwrap();
    }

    fn window(id: u64) -> serde_json::Value {
        json!({"id":id,"app_id":"fixture","title":"Test","is_focused":false,
          "workspace_id":u64::MAX,"layout":{"window_size":[400, 200]}})
    }

    #[test]
    fn event_stream_tracks_targets_and_rotates_tokens() {
        let mut view = Snapshot::offline("", 0);
        event(
            &mut view,
            json!({"WindowsChanged":{"windows":[window(u64::MAX),window(2)]}}),
        );
        assert_eq!(view.windows[0].id, u64::MAX.to_string());
        assert_eq!(
            view.windows[0].workspace_id.as_deref(),
            Some("18446744073709551615")
        );
        event(&mut view, json!({"WindowFocusChanged":{"id":2}}));
        assert!(view.windows[1].focused);
        let mut changed = window(u64::MAX);
        changed["is_focused"] = json!(true);
        event(
            &mut view,
            json!({"WindowOpenedOrChanged":{"window":changed}}),
        );
        assert!(view.windows[0].focused && !view.windows[1].focused);
        let old = view.windows[0].token.clone();
        event(
            &mut view,
            json!({"WindowLayoutsChanged":{"changes":[[u64::MAX,{"window_size":[123,456]}]]}}),
        );
        assert_ne!(view.windows[0].token, old);
        assert_eq!(view.windows[0].height, 456);
        let old = view.windows[0].token.clone();
        event(&mut view, json!({"WindowClosed":{"id":u64::MAX}}));
        event(
            &mut view,
            json!({"WindowOpenedOrChanged":{"window":window(u64::MAX)}}),
        );
        assert!(view.windows.iter().all(|w| w.token != old));
        let old = view.windows[0].token.clone();
        event(&mut view, json!({"WindowFocusChanged":{"id":null}}));
        assert!(view.windows.iter().all(|w| !w.focused && w.token != old));
        event(&mut view, json!({"WindowsChanged":{"windows":[]}}));
        assert!(view.windows.is_empty());
    }

    #[test]
    fn unrelated_events_ignored_but_malformed_changes_rejected() {
        assert!(decode(json!({"WorkspacesChanged":{"workspaces":[]}}))
            .unwrap()
            .is_none());
        assert!(decode(json!({"FutureEvent":{}})).unwrap().is_none());
        assert!(decode(json!({"WindowClosed":{"id":"3"}})).is_err());
        assert!(decode(json!({"WindowOpenedOrChanged":null})).is_err());
    }

    #[test]
    fn protocol_hints_are_conservative() {
        assert_eq!(classify(None), Protocol::Unknown);
        assert_eq!(
            classify(Some(Path::new("/usr/bin/xwayland-satellite"))),
            Protocol::Xwayland
        );
        assert_eq!(
            classify(Some(Path::new("/usr/bin/Xwayland"))),
            Protocol::Xwayland
        );
        assert_eq!(
            classify(Some(Path::new("/usr/bin/zenity"))),
            Protocol::Wayland
        );
    }

    #[test]
    fn only_read_only_requests_are_sent_and_eof_invalidates_the_view() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (close_tx, close_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let requests = b"\"Version\"\n\"EventStream\"\n";
            let mut got = vec![0; requests.len()];
            client.read_exact(&mut got).unwrap();
            assert_eq!(got, requests);
            writeln!(client, "{}", json!({"Ok":{"Version":"fixture"}})).unwrap();
            writeln!(client, "{}", json!({"Ok":"Handled"})).unwrap();
            writeln!(client, "{}", json!({"WorkspacesChanged":{"workspaces":[]}})).unwrap();
            writeln!(
                client,
                "{}",
                json!({"WindowsChanged":{"windows":[window(3)]}})
            )
            .unwrap();
            close_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        });
        let observer = Observer::default();
        let snapshot = observer.observe(path);
        assert!(snapshot.connected && !snapshot.input && !snapshot.capture);
        let selected = snapshot.windows[0].token.clone();
        close_tx.send(()).unwrap();
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while observer.state().running {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(observer.state().view.windows.is_empty());
        assert!(observer.capture(&selected).is_err());
    }
}
