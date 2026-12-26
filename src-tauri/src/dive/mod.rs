//! An in-memory conversation. The webview never handles an OAuth credential,
//! a raw RPC, an executable, or a microphone stream.
mod continuous;
mod local;
mod media;
mod pairing;
mod threads;

use crate::assistant;
use delulu_dive::{Card, Choice, Client, Provider, Result, Run};
pub(crate) use media::{meter, preempt, resume_after};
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
    Continuous,
    Configure {
        profile: Profile,
    },
    Finish,
    Cancel,
    Check,
    Options {
        captions: bool,
    },
    Connect {
        url: String,
        assisted: bool,
        remember: bool,
    },
    Retry,
    Disconnect,
    Forget,
    Halt,
    Recopy,
    Reopen,
    Launch,
    Review,
    Send {
        local: bool,
        text: String,
    },
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Profile {
    conversation: Choice,
    action: Choice,
    pause_ms: u32,
}

#[derive(Clone, Serialize)]
struct Message {
    user: bool,
    text: String,
    card: Option<Card>,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    active: bool,
    phase: &'static str,
    overlay: bool,
    level: f32,
    captions: bool,
    transcript: String,
    asked: String,
    reply: String,
    messages: Vec<Message>,
    drawing: Option<String>,
    continuous: bool,
    paused: bool,
    profile: Option<Profile>,
    providers: Vec<Provider>,
    card: Option<local::Card>,
    error: String,
    busy: bool,
    companion_busy: bool,
    main_approval: bool,
    companion_approval: bool,
    connecting: bool,
    assisted: bool,
    approval_seconds: Option<u64>,
    code: Option<&'static str>,
    running: bool,
    saved: bool,
    keyring: bool,
    remembered: bool,
    restoring: bool,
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
    hearing: bool,
    lanes: [std::collections::VecDeque<threads::Turn>; 2],
    work_id: u64,
    worker_run: Option<Run>,
    listening: bool,
    transcribing: bool,
    overlay: Option<AbortHandle>,
    auth: Option<AbortHandle>,
    tried_restore: bool,
    retry_at: Option<Instant>,
    code: Option<Arc<pairing::Code>>,
    approval_started: Option<Instant>,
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
        } else if self.listening || self.hearing {
            "listening"
        } else if self.transcribing {
            "thinking"
        } else if !v.error.is_empty() {
            "error"
        } else if self.approvals.contains(&true) || !v.transcript.is_empty() {
            "attention"
        } else if self
            .last_answer
            .is_some_and(|t| t.elapsed() < Duration::from_secs(12))
        {
            "done"
        } else if v.companion_busy {
            "thinking"
        } else if v.busy || self.local.is_some() {
            "working"
        } else if v.continuous {
            "listening"
        } else {
            "idle"
        }
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase(),
            approval_seconds: self
                .approval_started
                .map(|t| 300u64.saturating_sub(t.elapsed().as_secs())),
            code: self.code.as_ref().and_then(|c| c.status()),
            main_approval: self.approvals[0],
            companion_approval: self.approvals[1],
            ..self.view.clone()
        }
    }
    fn clear_audio(&mut self) -> Option<u64> {
        let recording = self.listening || self.transcribing;
        self.view.continuous = false;
        self.view.paused = false;
        self.hearing = false;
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
        self.approval_started = None;
        self.code = None;
        self.lanes = Default::default();
        self.local = None;
        self.approvals = [false; 2];
        self.caption.clear();
        self.last_answer = None;
        let v = &mut self.view;
        *v = Snapshot {
            t3: self.t3.is_some(),
            remembered: v.remembered,
            running: v.running,
            saved: v.saved,
            assisted: v.assisted,
            keyring: v.keyring,
            endpoint: std::mem::take(&mut v.endpoint),
            profile: v.profile.take(),
            providers: std::mem::take(&mut v.providers),
            main: v.main.take(),
            companion: v.companion.take(),
            captions: v.captions,
            ..Default::default()
        };
    }
}

#[derive(Clone)]
pub(crate) struct Dive(Arc<Mutex<State>>);
impl Default for Dive {
    fn default() -> Self {
        let mut state = State::default();
        state.view.captions = true;
        Self(Arc::new(Mutex::new(state)))
    }
}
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
pub(crate) fn desktop_listening(app: &AppHandle) -> bool {
    let d = session(app);
    let s = d.lock();
    (s.view.continuous || s.view.paused) && s.view.overlay
}
fn session(app: &AppHandle) -> Dive {
    app.state::<Dive>().inner().clone()
}

fn stop_drawing(app: &AppHandle) {
    if let Some(service) = app.try_state::<delulu_daemon::assistant::Assistant>() {
        service.stop_drawing();
    } else {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = assistant::assistant(app, json!({"op":"stop_drawing"})).await;
        });
    }
}
pub(crate) fn end(app: &AppHandle) {
    stop_drawing(app);
    let Some(d) = app.try_state::<Dive>() else {
        return;
    };
    let (voice, client, runs) = {
        let mut s = d.lock();
        let voice = s.clear_audio();
        let mut runs = threads::queued_runs(&mut s);
        runs.extend(std::mem::take(&mut s.runs).into_iter().flatten());
        s.reset();
        (voice, s.t3.clone(), runs)
    };
    media::cancel(app, voice);
    if let Some(client) = client {
        for run in runs {
            threads::interrupt(app.clone(), client.clone(), run);
        }
    }
    let _ = app.emit("dive-changed", ());
}

/// Bring T3 Code forward because the user pressed a button for it.
async fn navigate(thread: Option<String>) -> Result<()> {
    #[cfg(target_os = "linux")]
    return tokio::task::spawn_blocking(move || match thread {
        Some(link) => delulu_computer::navigate::thread(&link),
        None => delulu_computer::navigate::go("T3 Code"),
    })
    .await
    .map_err(|e| e.to_string())?
    .map(drop)
    .map_err(|e| format!("Open T3 Code yourself to continue. {e}"));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = thread;
        Err("Open T3 Code to continue.".into())
    }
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

/// One press starts the session, shows the pearl and opens the microphone.
/// Losing the race with End or Stop all ends quietly without listening.
async fn show_pearl(app: &AppHandle, d: &Dive) -> Result<()> {
    start(app, d).await?;
    for _ in 0..50 {
        {
            let s = d.lock();
            if !s.view.active
                || s.view.overlay
                || s.overlay.as_ref().is_none_or(|t| t.is_finished())
            {
                break;
            }
        }
        sleep(Duration::from_millis(80)).await;
    }
    // Right after launch the speech model is still loading.
    for _ in 0..100 {
        if assistant::idle(app) || !d.lock().view.active {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn dive(app: AppHandle, request: Request) -> Result<Snapshot> {
    let d = session(&app);
    match &request {
        Request::Listen | Request::Continuous => show_pearl(&app, &d).await?,
        Request::Send { .. } | Request::Check => start(&app, &d).await?,
        _ => {}
    }
    match request {
        Request::Status => pairing::discover(&d),
        Request::Retry => {
            d.lock().tried_restore = false;
            pairing::discover(&d);
        }
        Request::Recopy => pairing::recopy(&d).await?,
        Request::Reopen => pairing::reopen(&d)?,
        Request::Launch => navigate(None).await?,
        Request::Review => navigate(Some(threads::question(&d)?)).await?,
        Request::Halt => threads::halt(&app, &d),
        Request::Configure { profile } => threads::configure(&d, profile)?,
        Request::Start => start(&app, &d).await?,
        Request::End => end(&app),
        Request::Cancel => preempt(&app),
        Request::Options { captions } => d.lock().view.captions = captions,
        Request::Connect {
            url,
            assisted,
            remember,
        } => pairing::connect(&d, url, assisted, remember)?,
        Request::Forget => threads::detach(&d, false)?,
        Request::Disconnect => {
            threads::detach(&d, true)?;
            pairing::discover(&d);
        }
        op => {
            let epoch = {
                let s = d.lock();
                if !s.view.active {
                    return Err("Start Dive first.".into());
                }
                s.epoch
            };
            match op {
                Request::Continuous => continuous::start(&app, &d, epoch)?,
                Request::Listen => media::listen(&app, &d, epoch, false).await?,
                Request::Finish => media::finish(&app, &d, epoch).await?,
                Request::Check => local::send(&app, &d, epoch, "status", false).await?,
                Request::Send { local, text } => {
                    let text = text.trim();
                    if text.is_empty() || text.len() > 6000 {
                        return Err("Enter a request up to 6,000 bytes.".into());
                    }
                    if local {
                        local::send(&app, &d, epoch, text, true).await?;
                    } else {
                        threads::user(&app, &d, epoch, text, None)?;
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    let mut view = d.lock().snapshot();
    if view.active {
        view.drawing = app
            .try_state::<delulu_daemon::assistant::Assistant>()
            .and_then(|a| a.drawing());
    }
    Ok(view)
}

/// Shortcut launches never raise or focus a window. Even in the background,
/// finishing a clip only stages a transcript for review.
pub(crate) fn shortcut(app: &AppHandle, args: &[String]) -> bool {
    if args.iter().any(|a| a == "--end-dive") {
        end(app);
        return true;
    }
    let continuous = args.iter().any(|a| a == "--dive-live");
    let check = args.iter().any(|a| a == "--dive-check");
    if !check && !continuous && !args.iter().any(|a| a == "--dive") {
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
            if d.lock().view.continuous {
                preempt(&app);
                return Ok(());
            }
            if d.lock().listening {
                return media::finish(&app, &d, epoch).await;
            }
            if continuous {
                pairing::discover(&d);
            }
            for _ in 0..50 {
                let ready = {
                    let s = d.lock();
                    if !s.live(epoch) {
                        return Ok(());
                    }
                    s.view.overlay && !(continuous && s.view.restoring)
                };
                if ready {
                    break;
                }
                sleep(Duration::from_millis(80)).await;
            }
            if continuous {
                continuous::start(&app, &d, epoch)
            } else {
                media::listen(&app, &d, epoch, true).await
            }
        }
        .await;
        if let Err(message) = result {
            d.update(epoch, |s| s.view.error = message);
            let _ = app.emit("dive-changed", ());
        }
    });
    true
}
