//! `Computer` observes and has no input. `pointer` is the visible hand that Dive
//! uses on request: it shares the seat and lets go when the user takes over.
//! Titles and previews are ephemeral. Never log or put either in task history.

use serde::Serialize;

mod gesture;
pub use gesture::{Gesture, Key, Point};

#[cfg(target_os = "linux")]
mod capture;
#[cfg(target_os = "linux")]
pub mod navigate;
#[cfg(target_os = "linux")]
mod marks;
#[cfg(target_os = "linux")]
mod oyster;
#[cfg(target_os = "linux")]
pub mod pointer;
#[cfg(target_os = "linux")]
mod niri;

#[derive(Clone, Serialize)]
pub struct Window {
    /// Niri IDs are u64. Decimal strings avoid precision loss in webviews.
    pub id: String,
    /// Selection identity changes on replacement, disconnect and stop.
    pub token: String,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub pid: Option<i32>,
    pub workspace_id: Option<String>,
    pub focused: bool,
    pub width: i32,
    pub height: i32,
    pub protocol: Protocol,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Wayland,
    Xwayland,
    Unknown,
}

#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub connected: bool,
    pub version: Option<String>,
    pub revision: u64,
    pub capture: bool,
    pub input: bool,
    pub reason: String,
    pub windows: Vec<Window>,
}

impl Snapshot {
    fn offline(reason: &str, revision: u64) -> Self {
        Self {
            connected: false,
            version: None,
            revision,
            capture: false,
            input: false,
            reason: reason.into(),
            windows: Vec::new(),
        }
    }
}

#[derive(Serialize)]
pub struct Frame {
    pub token: String,
    pub width: u32,
    pub height: u32,
    /// Standard base64 PNG, without a data URL prefix.
    pub png: String,
}

#[derive(Clone, Default)]
pub struct Computer {
    #[cfg(target_os = "linux")]
    observer: niri::Observer,
}

impl Computer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts or refreshes an on-demand event subscription. Initial connect
    /// waits at most 250ms. Call off the audio / IPC event loop.
    pub fn snapshot(&self) -> Snapshot {
        #[cfg(target_os = "linux")]
        return self.observer.snapshot();
        #[cfg(not(target_os = "linux"))]
        Snapshot::offline("Window observation requires a Niri Wayland session.", 0)
    }

    /// Capture one selected toplevel. Caller must obtain explicit consent.
    pub fn capture(&self, token: &str) -> Result<Frame, String> {
        #[cfg(target_os = "linux")]
        return self.observer.capture(token);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = token;
            Err("Window capture requires a Niri Wayland session.".into())
        }
    }

    /// Submit only to a compositor with verified exclusive input. Stock Niri
    /// rejects the request without sending any input, even for a valid plan.
    pub fn gesture(&self, token: &str, gesture: Gesture) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return self.observer.gesture(token, gesture);
        #[cfg(not(target_os = "linux"))]
        gesture::request(&self.snapshot(), token, gesture)
    }

    /// Drop cached observations and invalidate in-flight results. A subsequent
    /// explicit snapshot starts a fresh subscription without replaying capture.
    pub fn stop(&self) {
        #[cfg(target_os = "linux")]
        self.observer.stop();
    }
}
