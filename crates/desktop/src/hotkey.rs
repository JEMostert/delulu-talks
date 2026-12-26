pub use crate::APP_ID;
pub const SHORTCUT_ID: &str = "dictate";
pub const DEFAULT_TRIGGER: &str = "Super+Z";
pub use crate::hotkey_types::HotkeyStatus;
/// The hold/tap rules live in `delulu-core` so the daemon shares them.
pub use delulu_core::gesture::{Command, Gesture, KeyEvent, HOLD_MS};
mod portal;

use portal::{Portal, PortalEvent, PortalSession};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

fn binding(trigger: Option<String>, error: Option<String>) -> HotkeyStatus {
    let trigger = trigger.filter(|t| !t.trim().is_empty());
    let error = if trigger.is_none() && crate::capabilities::niri_session() {
        let detail = error
            .as_deref()
            .unwrap_or("No shortcut assigned by the portal.");
        Some(format!("{detail} On Niri you can also bind delulu-talks --toggle, or use delulud press and release with a running dictation daemon."))
    } else {
        error
    };
    HotkeyStatus {
        bound: trigger.is_some(),
        trigger,
        error,
    }
}

pub struct Hotkey {
    status: Arc<Mutex<HotkeyStatus>>,
    session: Box<dyn PortalSession>,
    task: JoinHandle<()>,
}

impl Hotkey {
    pub async fn bind(
        preferred_trigger: &str,
        events: mpsc::UnboundedSender<KeyEvent>,
        on_status: Box<dyn Fn(HotkeyStatus) + Send + Sync>,
    ) -> (Option<Self>, HotkeyStatus) {
        let on_status: Arc<dyn Fn(HotkeyStatus) + Send + Sync> = Arc::from(on_status);
        let callback = Arc::clone(&on_status);
        let result = async {
            if let Some(data) = dirs::data_local_dir() {
                portal::ensure_desktop_entry(
                    std::path::Path::new("/usr/share/applications"),
                    &data.join("applications"),
                )
                .map_err(|e| e.to_string())?;
            }
            Self::bind_with(
                &portal::AshpdPortal,
                preferred_trigger,
                events,
                Box::new(move |status| callback(status)),
            )
            .await
        }
        .await;
        match result {
            Ok((hotkey, status)) => (Some(hotkey), status),
            Err(error) => {
                let status = binding(None, Some(error));
                on_status(status.clone());
                (None, status)
            }
        }
    }

    async fn bind_with(
        portal: &dyn Portal,
        preferred: &str,
        events: mpsc::UnboundedSender<KeyEvent>,
        on_status: Box<dyn Fn(HotkeyStatus) + Send + Sync>,
    ) -> Result<(Self, HotkeyStatus), String> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (session, trigger) = portal.open(&portal_trigger(preferred), tx).await?;
        let initial = binding(trigger, None);
        let status = Arc::new(Mutex::new(initial.clone()));
        let shared = Arc::clone(&status);
        let task = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    PortalEvent::Pressed => {
                        let _ = events.send(KeyEvent::Pressed);
                    }
                    PortalEvent::Released => {
                        let _ = events.send(KeyEvent::Released);
                    }
                    PortalEvent::Changed(trigger) => {
                        let next = binding(trigger, None);
                        let changed = {
                            let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
                            if current.bound == next.bound
                                && current.trigger == next.trigger
                                && current.error == next.error
                            {
                                false
                            } else {
                                *current = next.clone();
                                true
                            }
                        };
                        if changed {
                            on_status(next);
                        }
                    }
                    PortalEvent::Error(error) => {
                        let next = binding(None, Some(error));
                        *shared.lock().unwrap_or_else(|e| e.into_inner()) = next.clone();
                        on_status(next);
                    }
                }
            }
        });
        Ok((
            Self {
                status,
                session,
                task,
            },
            initial,
        ))
    }

    pub async fn configure(&self) -> Result<(), String> {
        self.session.configure().await
    }
    pub fn status(&self) -> HotkeyStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub async fn close(self) {
        self.task.abort();
        self.session.close().await;
    }
}

pub fn portal_trigger(accelerator: &str) -> String {
    let mut parts = accelerator
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let key = parts.pop().unwrap_or("space").to_lowercase();
    let mut result = parts
        .iter()
        .filter_map(|part| match part.to_lowercase().as_str() {
            "super" | "meta" | "command" => Some("LOGO"),
            "shift" => Some("SHIFT"),
            "ctrl" | "control" | "commandorcontrol" => Some("CTRL"),
            "alt" | "option" => Some("ALT"),
            _ => None,
        })
        .map(str::to_owned)
        .collect::<Vec<_>>();
    result.push(match key.as_str() {
        "enter" | "return" => "Return".into(),
        "escape" | "esc" => "Escape".into(),
        "tab" => "Tab".into(),
        _ => key,
    });
    result.join("+")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_id() {
        assert_eq!(APP_ID, "com.joran.delulu-talks");
    }
}

#[cfg(test)]
mod portal_tests {
    use super::portal::{Portal, PortalEvent, PortalSession};
    use super::*;
    use std::{future::Future, pin::Pin, sync::Mutex};

    struct Mock {
        sender: Mutex<Option<mpsc::UnboundedSender<PortalEvent>>>,
    }
    struct Session;
    impl Portal for Mock {
        fn open<'a>(
            &'a self,
            preferred: &'a str,
            sender: mpsc::UnboundedSender<PortalEvent>,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<(Box<dyn PortalSession>, Option<String>), String>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async move {
                assert_eq!(preferred, "LOGO+z");
                *self.sender.lock().unwrap() = Some(sender);
                Ok((
                    Box::new(Session) as Box<dyn PortalSession>,
                    Some("Super+Z from portal".into()),
                ))
            })
        }
    }
    impl PortalSession for Session {
        fn configure(&self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
            Box::pin(async { Ok(()) })
        }
        fn close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
    }
    #[tokio::test]
    async fn mock_events_and_status() {
        let mock = Mock {
            sender: Mutex::new(None),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (status_tx, mut status_rx) = mpsc::unbounded_channel();
        let (hotkey, initial) = Hotkey::bind_with(
            &mock,
            DEFAULT_TRIGGER,
            tx,
            Box::new(move |status| {
                let _ = status_tx.send(status);
            }),
        )
        .await
        .unwrap();
        assert_eq!(initial.trigger.as_deref(), Some("Super+Z from portal"));
        let sender = mock.sender.lock().unwrap().clone().unwrap();
        sender.send(PortalEvent::Pressed).unwrap();
        sender.send(PortalEvent::Released).unwrap();
        sender
            .send(PortalEvent::Changed(Some("Portal description".into())))
            .unwrap();
        assert_eq!(rx.recv().await, Some(KeyEvent::Pressed));
        assert_eq!(rx.recv().await, Some(KeyEvent::Released));
        assert_eq!(
            status_rx.recv().await.unwrap().trigger.as_deref(),
            Some("Portal description")
        );
        assert_eq!(
            hotkey.status().trigger.as_deref(),
            Some("Portal description")
        );
        sender
            .send(PortalEvent::Changed(Some("  ".into())))
            .unwrap();
        let revoked = status_rx.recv().await.unwrap();
        assert!(!revoked.bound && revoked.trigger.is_none());
        hotkey.configure().await.unwrap();
        hotkey.close().await;
    }
    #[test]
    fn triggers() {
        assert_eq!(portal_trigger("Super+Shift+Space"), "LOGO+SHIFT+space");
        assert_eq!(portal_trigger("Super+Z"), "LOGO+z");
    }
    #[test]
    fn desktop_entry_is_hidden_and_respects_existing_files() {
        let base = std::env::temp_dir().join(format!(
            "delulu-desktop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let system = base.join("system");
        let target = base.join("user");
        std::fs::create_dir_all(&system).unwrap();
        portal::ensure_desktop_entry(&system, &target).unwrap();
        let file = target.join(format!("{APP_ID}.desktop"));
        let contents = std::fs::read_to_string(&file).unwrap();
        assert!(contents.contains("NoDisplay=true"));
        std::fs::write(&file, "existing").unwrap();
        portal::ensure_desktop_entry(&system, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "existing");
        std::fs::write(system.join(format!("{APP_ID}.desktop")), "system").unwrap();
        portal::ensure_desktop_entry(&system, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "existing");
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_file(system.join(format!("{APP_ID}.desktop"))).unwrap();
        portal::ensure_desktop_entry(&system, &target).unwrap();
        assert!(file.exists());
        std::fs::write(system.join(format!("{APP_ID}.desktop")), "system").unwrap();
        portal::ensure_desktop_entry(&system, &target).unwrap();
        assert!(!file.exists());
        std::fs::remove_dir_all(base).unwrap();
    }
}
