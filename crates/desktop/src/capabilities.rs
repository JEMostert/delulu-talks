//! Niri focus checks for an intentional dictation paste. A compositor name or
//! an advertised virtual keyboard alone cannot establish an insertion target.

use rustix::net::{sockopt::socket_peercred, UCred};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub(crate) fn niri_session() -> bool {
    std::env::var_os("NIRI_SOCKET").is_some_and(|s| !s.is_empty())
        || ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP"]
            .iter()
            .any(|name| {
                std::env::var(name)
                    .is_ok_and(|s| s.split(':').any(|part| part.eq_ignore_ascii_case("niri")))
            })
}

pub(crate) struct Ipc {
    socket: BufReader<UnixStream>,
    pub peer: UCred,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Timestamp {
    secs: u64,
    nanos: u32,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Window {
    id: u64,
    pid: i32,
    is_focused: bool,
    // Returning to the same window is still a new focus, so id alone won't do.
    focus_timestamp: Timestamp,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Focus {
    pub peer: UCred,
    window: Window,
}

impl Ipc {
    pub fn connect() -> Result<Self, String> {
        let path = std::env::var_os("NIRI_SOCKET").ok_or("Missing NIRI_SOCKET")?;
        let socket =
            UnixStream::connect(path).map_err(|e| format!("Niri socket unavailable: {e}"))?;
        Self::open(socket).map_err(|e| format!("Cannot check the Niri session: {e}"))
    }

    fn open(socket: UnixStream) -> std::io::Result<Self> {
        let timeout = Some(Duration::from_millis(60));
        socket.set_read_timeout(timeout)?;
        socket.set_write_timeout(timeout)?;
        let peer = socket_peercred(&socket)?;
        if peer.uid != rustix::process::geteuid() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            socket: BufReader::new(socket),
            peer,
        })
    }

    fn query(&mut self, kind: &str) -> Option<serde_json::Value> {
        writeln!(self.socket.get_mut(), "\"{kind}\"").ok()?;
        let mut reply = Vec::new();
        self.socket
            .by_ref()
            .take(64 * 1024)
            .read_until(b'\n', &mut reply)
            .ok()?;
        if reply.last() != Some(&b'\n') {
            return None;
        }
        let mut value: serde_json::Value = serde_json::from_slice(&reply).ok()?;
        Some(value.get_mut("Ok")?.get_mut(kind)?.take())
    }

    pub fn probe(&mut self) -> Result<(), String> {
        self.query("Version")
            .filter(|value| value.as_str().is_some_and(|s| !s.is_empty()))
            .map(|_| ())
            .ok_or_else(|| "Niri IPC did not answer the version probe".into())
    }

    pub fn focus(&mut self) -> Result<Focus, String> {
        if self
            .query("OverviewState")
            .and_then(|v| v["is_open"].as_bool())
            != Some(false)
        {
            return Err("Cannot paste while the Niri overview is open or unknown".into());
        }
        let window = self
            .query("FocusedWindow")
            .and_then(|value| serde_json::from_value::<Window>(value).ok())
            .filter(|w| w.is_focused && w.pid > 0 && w.focus_timestamp.nanos < 1_000_000_000)
            .ok_or("Niri could not verify a focused window")?;
        Ok(Focus {
            peer: self.peer,
            window,
        })
    }

    pub fn verify(&mut self, target: &Focus) -> Result<(), String> {
        if self.focus()? != *target {
            return Err("Focus changed since dictation started. Paste manually.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(replies: Vec<serde_json::Value>) -> Ipc {
        let (client, server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            for reply in replies {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let request = serde_json::from_str::<String>(&line).unwrap();
                assert!(matches!(
                    request.as_str(),
                    "Version" | "OverviewState" | "FocusedWindow"
                ));
                writeln!(reader.get_mut(), "{}", json!({"Ok": {request: reply}})).unwrap();
            }
        });
        Ipc::open(client).unwrap()
    }

    fn window() -> serde_json::Value {
        json!({"id": 8, "pid": 42, "is_focused": true, "title": "not retained",
               "focus_timestamp": {"secs": 7, "nanos": 44}})
    }

    #[test]
    fn only_a_stable_focus_can_receive_a_shortcut() {
        let overview = json!({"is_open":false});
        let target = fixture(vec![overview.clone(), window()]).focus().unwrap();
        let verify = |w| fixture(vec![overview.clone(), w]).verify(&target);
        assert!(verify(window()).is_ok());
        for (field, value) in [
            ("id", json!(9)),
            ("pid", json!(43)),
            ("is_focused", json!(false)),
            ("focus_timestamp", json!({"secs": 7, "nanos": 45})),
            ("focus_timestamp", json!(null)),
        ] {
            let mut changed = window();
            changed[field] = value;
            assert!(verify(changed).is_err());
        }
        assert!(verify(json!(null)).is_err());
        assert!(fixture(vec![json!({"is_open":true})])
            .verify(&target)
            .is_err());
        assert!(fixture(vec![]).verify(&target).is_err());
    }
}
