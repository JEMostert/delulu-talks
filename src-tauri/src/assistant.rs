//! Assistant speech stays in memory until the user reviews and submits it.
//! It never enters dictation's cleanup, History, clipboard or insertion path.
use crate::{
    client,
    state::{status_value, Shell},
};
use delulu_daemon::{
    assistant::{self as service, Assistant},
    client::Client,
    instance::{BindError, Instance},
    server::{Daemon, Options},
};
use delulu_proto::api::AssistantParams;
use serde_json::Value;
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;
use tauri::Manager;

#[derive(Default)]
pub(crate) struct Voice {
    recorder: delulu_audio::Recorder,
    generation: Mutex<Capture>,
}
#[derive(Default)]
struct Capture {
    serial: u64,
    dive: Option<u64>,
}

impl Voice {
    fn cancel(&self) {
        let mut generation = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        generation.serial = generation.serial.wrapping_add(1);
        self.recorder.cancel();
    }

    pub(crate) fn cancel_dive(&self, id: u64) {
        let mut generation = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        if generation.dive == Some(id) {
            generation.serial = generation.serial.wrapping_add(1);
            self.recorder.cancel();
        }
    }

    fn expire(&self, expected: u64) {
        // Serialize the check with stop/start. An old timer must never
        // cancel a later recording or a clip already being transcribed.
        let mut generation = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        if generation.serial == expected && self.recorder.is_recording() {
            generation.serial = generation.serial.wrapping_add(1);
            self.recorder.cancel();
        }
    }
}

pub(crate) fn cancel_voice(app: &tauri::AppHandle) {
    crate::dive::preempt(app);
    if let Some(voice) = app.try_state::<Arc<Voice>>() {
        voice.cancel()
    }
}

/// The default app retains ownership of the microphone, overlay and FM.
/// Share one Assistant with CLI clients, unless a daemon already owns IPC.
pub(crate) fn start(app: &tauri::AppHandle) {
    let instance = match client::socket() {
        Some(path) => match Instance::bind(&path) {
            Ok(instance) => Some(instance),
            Err(BindError::AlreadyRunning(_)) => return,
            Err(e) => {
                eprintln!("Assistant local socket unavailable: {e}");
                None
            }
        },
        None => None,
    };
    let engine = app.state::<Shell>().engine.clone();
    let handle = app.clone();
    let assistant = Assistant::new(
        service::speech(Some(engine)),
        Arc::new(move || {
            let shell = handle.state::<Shell>();
            matches!(
                status_value(&shell).phase.as_str(),
                "recording" | "transcribing" | "loadingModel"
            ) || shell.mic.load(Ordering::Acquire)
                || shell.recorder.is_recording()
                || handle.state::<Arc<Voice>>().recorder.is_recording()
        }),
    );
    let voice = app.state::<Arc<Voice>>().inner().clone();
    let on_stop = app.clone();
    let assistant = assistant.with_stop(move || {
        crate::dive::end(&on_stop);
        voice.cancel();
    });
    app.manage(assistant.clone());
    #[cfg(target_os = "linux")]
    tauri::async_runtime::spawn(assistant.clone().monitor_lock());
    if let Some(mut instance) = instance {
        tauri::async_runtime::spawn(async move {
            let Some(listener) = instance.take_listener() else {
                return;
            };
            let Ok(listener) = tokio::net::UnixListener::from_std(listener) else {
                return;
            };
            let daemon = Daemon::new(Options::default());
            daemon.enable_assistant(assistant);
            daemon.serve(listener, std::future::pending()).await;
            drop(instance);
        });
    }
}

pub(crate) fn can_speak(app: &tauri::AppHandle) -> bool {
    if app.state::<Arc<Voice>>().recorder.is_recording() {
        return false;
    }
    if let Some(shell) = app.try_state::<Shell>() {
        matches!(status_value(&shell).phase.as_str(), "idle" | "needsSetup")
            && !shell.mic.load(Ordering::Acquire)
            && !shell.recorder.is_recording()
    } else {
        client::cmd_get_status(app.clone()).phase == "idle"
    }
}

pub(crate) fn idle(app: &tauri::AppHandle) -> bool {
    if let Some(shell) = app.try_state::<Shell>() {
        status_value(&shell).phase == "idle"
            && !shell.mic.load(Ordering::Acquire)
            && !shell.recorder.is_recording()
    } else {
        client::cmd_get_status(app.clone()).phase == "idle"
    }
}

#[tauri::command]
pub(crate) async fn assistant(app: tauri::AppHandle, request: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if request["op"] == "stop_all" {
            crate::dive::end(&app);
            cancel_voice(&app)
        }
        if let Some(local) = app.try_state::<Assistant>() {
            return local.call(request);
        }
        let path = client::socket().ok_or("Assistant socket unavailable.")?;
        let mut client = Client::connect(&path, "assistant-window").map_err(|e| e.to_string())?;
        client
            .call(AssistantParams { request })
            .map(|r| r.response)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn assistant_voice(
    app: tauri::AppHandle,
    action: String,
) -> Result<String, String> {
    if action == "start" {
        crate::dive::preempt(&app);
    }
    voice_action(app, action, None).await
}

pub(crate) async fn voice_action(
    app: tauri::AppHandle,
    action: String,
    dive: Option<u64>,
) -> Result<String, String> {
    let voice = app.state::<Arc<Voice>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || match action.as_str() {
        "start" => {
            if !idle(&app) {
                return Err("Wait for Talks to be ready before recording a task.".into());
            }
            let mut generation = voice.generation.lock().unwrap_or_else(|e| e.into_inner());
            let level: Box<dyn Fn(f32) + Send> = if let Some(id) = dive {
                crate::dive::meter(&app, id)?
            } else {
                Box::new(|_| {})
            };
            voice
                .recorder
                .start(service::settings().microphone.as_deref(), level)
                .map_err(|e| e.to_string())?;
            generation.serial = generation.serial.wrapping_add(1);
            generation.dive = dive;
            let session = generation.serial;
            if !idle(&app) {
                voice.recorder.cancel();
                return Err("Assistant recording interrupted.".into());
            }
            let weak = Arc::downgrade(&voice);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                if let Some(voice) = weak.upgrade() {
                    tauri::async_runtime::spawn_blocking(move || voice.expire(session));
                }
            });
            Ok(String::new())
        }
        "stop" => {
            let generation = voice.generation.lock().unwrap_or_else(|e| e.into_inner());
            if generation.dive != dive {
                return Err("That recording has ended.".into());
            }
            let clip = voice
                .recorder
                .stop()
                .map_err(|_| "Recording interrupted or expired. Try again.".to_string())?;
            let session = generation.serial;
            drop(generation);
            if !idle(&app) || clip.samples.is_empty() {
                return Err("No task recorded. Try again when Talks is idle.".into());
            }
            let sender = app.try_state::<Shell>().map(|s| s.engine.clone());
            let text = service::speech(sender)(clip.samples)?;
            if voice
                .generation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .serial
                != session
            {
                return Err("Recording cancelled.".into());
            }
            if text.trim().is_empty() {
                return Err("No speech detected.".into());
            }
            Ok(text)
        }
        "cancel" => {
            let mut generation = voice.generation.lock().unwrap_or_else(|e| e.into_inner());
            if generation.dive == dive {
                generation.serial = generation.serial.wrapping_add(1);
                voice.recorder.cancel();
            }
            Ok(String::new())
        }
        _ => Err("Unknown recording action.".into()),
    })
    .await
    .map_err(|e| e.to_string())?
}
