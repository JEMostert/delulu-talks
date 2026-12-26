//! An in-memory conversation. The webview never handles an OAuth credential,
//! a raw RPC, an executable, or a microphone stream.
mod local;
mod media;
mod threads;

use crate::assistant;
use delulu_dive::{Client, Result, Run};
pub(crate) use media::{meter, preempt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{task::AbortHandle, time::sleep};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Request {
    Status,
    Start,
    End,
    Listen,
    Finish,
    Cancel,
    Silence,
    Check,
    Options { speak: bool, captions: bool },
    Connect { url: String },
    Disconnect,
    Forget,
    Send { target: Target, text: String },
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Target {
    Local,
    Main,
    Companion,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    active: bool,
    phase: &'static str,
    overlay: bool,
    level: f32,
    speak: bool,
    captions: bool,
    transcript: String,
    asked: String,
    reply: String,
    companion_reply: String,
    main_reply: String,
    card: Option<local::Card>,
    error: String,
    busy: bool,
    companion_busy: bool,
    main_approval: bool,
    companion_approval: bool,
    connecting: bool,
    t3: bool,
    endpoint: String,
    main: Option<String>,
    companion: Option<String>,
}

#[derive(Default)]
struct State {
    view: Snapshot,
    epoch: u64,
    voice_id: u64,
    listening: bool,
    transcribing: bool,
    speech: Option<AbortHandle>,
    overlay: Option<AbortHandle>,
    auth: Option<AbortHandle>,
    t3: Option<Arc<Client>>,
    runs: [Option<Run>; 2],
    approvals: [bool; 2],
    local: Option<String>,
    caption: String,
    last_answer: Option<Instant>,
}

impl State {
    fn live(&self, epoch: u64) -> bool {
        self.view.active && self.epoch == epoch
    }
    fn phase(&self) -> &'static str {
        let v = &self.view;
        if !v.active {
            "off"
        } else if self.listening {
            "listening"
        } else if self.transcribing {
            "thinking"
        } else if self.speech.is_some() {
            "speaking"
        } else if !v.error.is_empty() {
            "error"
        } else if self.approvals.contains(&true) || !v.transcript.is_empty() {
            "attention"
        } else if self
            .last_answer
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            "done"
        } else if v.busy || v.companion_busy || self.local.is_some() {
            "thinking"
        } else {
            "idle"
        }
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase(),
            main_approval: self.approvals[0],
            companion_approval: self.approvals[1],
            ..self.view.clone()
        }
    }
    fn silence(&mut self) {
        if let Some(task) = self.speech.take() {
            task.abort()
        }
    }
    fn clear_audio(&mut self) -> Option<u64> {
        self.silence();
        let recording = self.listening || self.transcribing;
        self.listening = false;
        self.transcribing = false;
        self.view.level = 0.;
        recording.then_some(self.voice_id)
    }
    fn reset(&mut self) {
        self.epoch += 1;
        if let Some(task) = self.overlay.take() {
            task.abort()
        }
        if let Some(task) = self.auth.take() {
            task.abort()
        }
        self.local = None;
        self.approvals = [false; 2];
        self.caption.clear();
        self.last_answer = None;
        let v = &mut self.view;
        *v = Snapshot {
            t3: self.t3.is_some(),
            endpoint: if self.t3.is_some() {
                std::mem::take(&mut v.endpoint)
            } else {
                String::new()
            },
            main: v.main.take(),
            companion: v.companion.take(),
            speak: v.speak,
            captions: v.captions,
            ..Default::default()
        };
    }
}

#[derive(Clone, Default)]
pub(crate) struct Dive(Arc<Mutex<State>>);
impl Dive {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn update(&self, epoch: u64, f: impl FnOnce(&mut State)) -> bool {
        let mut s = self.lock();
        if !s.live(epoch) {
            return false;
        }
        f(&mut s);
        true
    }
}
fn session(app: &AppHandle) -> Dive {
    app.state::<Dive>().inner().clone()
}

pub(crate) fn end(app: &AppHandle) {
    let Some(d) = app.try_state::<Dive>() else {
        return;
    };
    let (voice, client, runs) = {
        let mut s = d.lock();
        let voice = s.clear_audio();
        let runs = std::mem::take(&mut s.runs);
        s.reset();
        (voice, s.t3.clone(), runs)
    };
    media::cancel(app, voice);
    if let Some(client) = client {
        for run in runs.into_iter().flatten() {
            threads::interrupt(app.clone(), client.clone(), run);
        }
    }
    let _ = app.emit("dive-changed", ());
}

async fn guard(app: &AppHandle) -> Result<u64> {
    let reply = assistant::assistant(app.clone(), json!({"op":"dive_guard"})).await?;
    reply["stopGeneration"]
        .as_u64()
        .ok_or_else(|| "Update the local Delulu daemon to use Dive.".into())
}

async fn start(app: &AppHandle, d: &Dive) -> Result<()> {
    let epoch = {
        let s = d.lock();
        if s.view.active {
            return Ok(());
        }
        s.epoch
    };
    let generation = guard(app).await?;
    {
        let mut s = d.lock();
        if s.epoch != epoch {
            return Err("Dive was stopped.".into());
        }
        if s.view.active {
            return Ok(());
        }
        s.view.active = true;
        s.view.error.clear();
        s.overlay = Some(tokio::spawn(media::overlay(app.clone(), epoch)).abort_handle());
    }
    let _ = app.emit("dive-changed", ());
    // In client mode another process receives lock and Stop all events.
    if app
        .try_state::<delulu_daemon::assistant::Assistant>()
        .is_none()
    {
        let app = app.clone();
        let d = d.clone();
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_millis(500)).await;
                if !d.lock().live(epoch) {
                    break;
                }
                let current = tokio::time::timeout(Duration::from_secs(2), guard(&app)).await;
                if !matches!(current,Ok(Ok(value)) if value==generation) {
                    if d.lock().live(epoch) {
                        end(&app)
                    }
                    break;
                }
            }
        });
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn dive(app: AppHandle, request: Request) -> Result<Snapshot> {
    let d = session(&app);
    match request {
        Request::Status => {}
        Request::Start => start(&app, &d).await?,
        Request::End => end(&app),
        Request::Silence => d.lock().silence(),
        Request::Cancel => preempt(&app),
        Request::Options { speak, captions } => {
            let mut s = d.lock();
            s.view.speak = speak;
            s.view.captions = captions;
            if !speak {
                s.silence()
            }
        }
        Request::Connect { url } => threads::connect(&d, url)?,
        Request::Forget => threads::detach(&d, false)?,
        Request::Disconnect => threads::detach(&d, true)?,
        op => {
            let epoch = {
                let s = d.lock();
                if !s.view.active {
                    return Err("Start Dive first.".into());
                }
                s.epoch
            };
            match op {
                Request::Listen => media::listen(&app, &d, epoch, false).await?,
                Request::Finish => media::finish(&app, &d, epoch).await?,
                Request::Check => local::send(&app, &d, epoch, "status", false).await?,
                Request::Send { target, text } => {
                    let text = text.trim();
                    if text.is_empty() || text.len() > 6000 {
                        return Err("Enter a request up to 6,000 bytes.".into());
                    }
                    match target {
                        Target::Local => local::send(&app, &d, epoch, text, true).await?,
                        Target::Main | Target::Companion => threads::send(
                            &app,
                            &d,
                            epoch,
                            text,
                            matches!(target, Target::Companion),
                        )?,
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    let view = d.lock().snapshot();
    Ok(view)
}

/// Shortcut launches never raise or focus a window. Even in the background,
/// finishing a clip only stages a transcript for review.
pub(crate) fn shortcut(app: &AppHandle, args: &[String]) -> bool {
    if args.iter().any(|a| a == "--end-dive") {
        end(app);
        return true;
    }
    let check = args.iter().any(|a| a == "--dive-check");
    if !check && !args.iter().any(|a| a == "--dive") {
        return false;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let d = session(&app);
        let epoch = d.lock().epoch;
        let result = async {
            start(&app, &d).await?;
            if check {
                return local::send(&app, &d, epoch, "status", false).await;
            }
            if d.lock().listening {
                return media::finish(&app, &d, epoch).await;
            }
            for _ in 0..50 {
                let ready = {
                    let s = d.lock();
                    if !s.live(epoch) {
                        return Ok(());
                    }
                    s.view.overlay
                };
                if ready {
                    break;
                }
                sleep(Duration::from_millis(80)).await;
            }
            media::listen(&app, &d, epoch, true).await
        }
        .await;
        if let Err(message) = result {
            d.update(epoch, |s| s.view.error = message);
            let _ = app.emit("dive-changed", ());
        }
    });
    true
}
