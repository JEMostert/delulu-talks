use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

pub(crate) fn cancel(app: &AppHandle, voice: Option<u64>) {
    if let Some(id) = voice {
        app.state::<Arc<assistant::Voice>>().cancel_dive(id);
    }
}
pub(crate) fn preempt(app: &AppHandle) {
    if let Some(d) = app.try_state::<Dive>() {
        let voice = d.lock().clear_audio();
        cancel(app, voice)
    }
}

/// Called under the shared recorder lock. A delayed start after Stop all or a
/// dictation takeover must never reopen the microphone.
pub(crate) fn meter(app: &AppHandle, id: u64) -> Result<Box<dyn Fn(f32) + Send>> {
    let d = session(app);
    let valid = |s: &State| s.listening && s.voice_id == id;
    if !valid(&d.lock()) {
        return Err("Recording cancelled.".into());
    }
    Ok(Box::new(move |rms| {
        if let Ok(mut s) = d.0.try_lock() {
            if s.listening && s.voice_id == id {
                s.view.level = delulu_overlay::audible_level(rms)
            }
        }
    }))
}

pub(super) async fn listen(app: &AppHandle, d: &Dive, epoch: u64, background: bool) -> Result<()> {
    let visible = !background
        && app
            .get_webview_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true));
    let id = {
        let mut s = d.lock();
        if !s.live(epoch) || s.listening || s.transcribing {
            return Err("Wait for the current recording to finish.".into());
        }
        if !s.view.overlay && !visible {
            return Err("Open Dive to record. The desktop pearl is unavailable.".into());
        }
        s.silence();
        s.voice_id += 1;
        s.listening = true;
        s.view.transcript.clear();
        s.view.error.clear();
        s.voice_id
    };
    if let Err(e) = assistant::voice_action(app.clone(), "start".into(), Some(id)).await {
        d.update(epoch, |s| {
            if s.voice_id == id {
                s.listening = false;
                s.view.level = 0.;
            }
        });
        return Err(e);
    }
    let app = app.clone();
    let d = d.clone();
    tokio::spawn(async move {
        sleep(Duration::from_secs(60)).await;
        let expired = {
            let mut s = d.lock();
            if s.live(epoch) && s.voice_id == id && s.listening {
                s.view.error = "Recording expired after one minute. Try a shorter message.".into();
                s.clear_audio()
            } else {
                None
            }
        };
        cancel(&app, expired)
    });
    Ok(())
}

pub(super) async fn finish(app: &AppHandle, d: &Dive, epoch: u64) -> Result<()> {
    let id = {
        let mut s = d.lock();
        if !s.live(epoch) || !s.listening {
            return Err("No Dive recording in progress.".into());
        }
        s.listening = false;
        s.transcribing = true;
        s.view.level = 0.;
        s.voice_id
    };
    let text = assistant::voice_action(app.clone(), "stop".into(), Some(id)).await;
    {
        let mut s = d.lock();
        if !s.live(epoch) || !s.transcribing || s.voice_id != id {
            return Err("Recording cancelled.".into());
        }
        s.transcribing = false;
        s.view.transcript = text?;
    }
    let _ = app.emit("dive-review", ());
    Ok(())
}

fn cue(s: &State) -> String {
    let label = if !s.view.captions {
        ""
    } else {
        match s.phase() {
            "listening" => "Listening",
            "attention" if !s.view.transcript.is_empty() => "Review your words in Dive",
            "attention" => "Review the request in T3",
            "thinking" if s.transcribing => "Transcribing",
            "thinking" => "Working",
            "speaking" | "done" => &s.caption,
            "error" => "Check Dive for details",
            _ => "",
        }
    };
    let level = (s.view.level * 100.).round() / 100.;
    let msg =
        json!({"state":s.phase(),"level":level,"label":label.chars().take(96).collect::<String>()});
    format!("{msg}\n")
}

async fn draw(d: &Dive, epoch: u64) -> Option<()> {
    let mut child = Command::new(delulu_overlay::native_pill()?)
        .arg("--dive")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    input.write_all(b"{\"state\":\"idle\"}\n").await.ok()?;
    let mut ready = [0; 11];
    timeout(
        Duration::from_secs(3),
        child.stdout.as_mut()?.read_exact(&mut ready),
    )
    .await
    .ok()?
    .ok()?;
    if &ready != b"dive-ready\n" || !d.update(epoch, |s| s.view.overlay = true) {
        return None;
    }
    let mut previous = String::new();
    loop {
        let (json, listening) = {
            let s = d.lock();
            if !s.live(epoch) {
                return None;
            }
            (cue(&s), s.listening)
        };
        // The helper deliberately decays stale levels. Send sustained
        // vowels even when their rounded level hasn't changed.
        let delay = Duration::from_millis(if listening { 33 } else { 100 });
        if json != previous || listening {
            timeout(Duration::from_secs(1), input.write_all(json.as_bytes()))
                .await
                .ok()?
                .ok()?;
            previous = json;
        }
        tokio::select! {
            _=child.wait()=>return None,
            _=sleep(delay)=>{}
        }
    }
}

pub(super) async fn overlay(app: AppHandle, epoch: u64) {
    let d = session(&app);
    draw(&d, epoch).await;
    let voice = {
        let mut s = d.lock();
        if !s.live(epoch) {
            return;
        }
        let lost = s.view.overlay;
        s.view.overlay = false;
        if lost && s.listening {
            s.view.error = "The desktop pearl closed. Recording stopped.".into();
            s.clear_audio()
        } else {
            None
        }
    };
    cancel(&app, voice);
}

async fn play(text: &str) -> std::io::Result<bool> {
    let mut child = Command::new(delulu_radio::voice::cli_path())
        .arg("speak")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().expect("piped stdin");
    input.write_all(text.as_bytes()).await?;
    drop(input);
    Ok(child.wait().await?.success())
}

pub(super) fn answer(app: &AppHandle, d: &Dive, s: &mut State, text: &str) {
    s.last_answer = Some(Instant::now());
    s.caption = text
        .split_whitespace()
        .take(22)
        .collect::<Vec<_>>()
        .join(" ");
    if !s.view.speak || s.listening || s.transcribing || !assistant::can_speak(app) {
        return;
    }
    s.silence();
    let epoch = s.epoch;
    let d = d.clone();
    let text = text.chars().take(500).collect::<String>();

    let task = tokio::spawn(async move {
        let id = tokio::task::id();
        let success = matches!(
            timeout(Duration::from_secs(90), play(&text)).await,
            Ok(Ok(true))
        );
        d.update(epoch, |s| {
            if s.speech.as_ref().is_some_and(|task| task.id() == id) {
                s.speech = None;
                if !success {
                    s.view.error =
                        "Could not speak the reply. Check your local voice model and audio output."
                            .into()
                }
            }
        });
    });
    s.speech = Some(task.abort_handle());
}
