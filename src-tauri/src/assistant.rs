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
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;
use tauri::Manager;

#[derive(Default)]
pub(crate) struct Voice {
    recorder: delulu_audio::Recorder,
    generation: AtomicU64,
}
impl Voice {
    fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.recorder.cancel();
    }
}

pub(crate) fn cancel_voice(app: &tauri::AppHandle) {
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
    let assistant = assistant.with_stop(move || voice.cancel());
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

fn idle(app: &tauri::AppHandle) -> bool {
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
    let voice = app.state::<Arc<Voice>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || match action.as_str() {
        "start" => {
            if !idle(&app) {
                return Err("Wait for Talks to be ready before recording a task.".into());
            }
            let generation = voice.generation.fetch_add(1, Ordering::SeqCst) + 1;
            voice
                .recorder
                .start(service::settings().microphone.as_deref(), Box::new(|_| {}))
                .map_err(|e| e.to_string())?;
            if !idle(&app) || voice.generation.load(Ordering::SeqCst) != generation {
                voice.cancel();
                return Err("Assistant recording interrupted.".into());
            }
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(60));
                if voice.generation.load(Ordering::SeqCst) == generation {
                    voice.cancel()
                }
            });
            Ok(String::new())
        }
        "stop" => {
            let generation = voice.generation.load(Ordering::SeqCst);
            let clip = voice
                .recorder
                .stop()
                .map_err(|_| "Recording interrupted or expired. Try again.".to_string())?;
            if !idle(&app) || clip.samples.is_empty() {
                return Err("No task recorded. Try again when Talks is idle.".into());
            }
            let sender = app.try_state::<Shell>().map(|s| s.engine.clone());
            let text = service::speech(sender)(clip.samples)?;
            if voice.generation.load(Ordering::SeqCst) != generation {
                return Err("Recording cancelled.".into());
            }
            if text.trim().is_empty() {
                return Err("No speech detected.".into());
            }
            Ok(text)
        }
        "cancel" => {
            voice.cancel();
            Ok(String::new())
        }
        _ => Err("Unknown recording action.".into()),
    })
    .await
    .map_err(|e| e.to_string())?
}
