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

/// Live listening the user started comes back once the microphone is free.
/// Call before `preempt` and run the result after it. Stop, End, a lock and
/// Stop all clear the pause, so none of them can reopen the microphone.
pub(crate) fn resume_after(app: &AppHandle) -> Option<impl FnOnce()> {
    let d = app.try_state::<Dive>()?.inner().clone();
    {
        let s = d.lock();
        if !s.view.active || !(s.view.continuous || s.view.paused) {
            return None;
        }
    }
    let app = app.clone();
    Some(move || {
        let Some((epoch, id)) = pause(&mut d.lock()) else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            let mut quiet = 0;
            // Idle twice in a row: never slip in between recording and typing.
            while quiet < 2 {
                sleep(Duration::from_millis(300)).await;
                if !waiting(&d.lock(), epoch, id) {
                    return;
                }
                quiet = if assistant::idle(&app) { quiet + 1 } else { 0 };
            }
            if !waiting(&d.lock(), epoch, id) {
                return;
            }
            if let Err(message) = continuous::start(&app, &d, epoch) {
                d.update(epoch, |s| {
                    if waiting(s, epoch, id) {
                        s.view.paused = false;
                        s.view.error = message;
                    }
                });
            }
        });
    })
}
fn pause(s: &mut State) -> Option<(u64, u64)> {
    if !s.view.active {
        return None;
    }
    s.view.paused = true;
    s.voice_id += 1;
    Some((s.epoch, s.voice_id))
}
fn waiting(s: &State, epoch: u64, id: u64) -> bool {
    s.live(epoch) && s.view.paused && s.voice_id == id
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
        if !s.live(epoch) || s.listening || s.transcribing || s.view.continuous {
            return Err("Wait for the current recording to finish.".into());
        }
        if !s.view.overlay && !visible {
            return Err("Open Dive to record. The desktop pearl is unavailable.".into());
        }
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
    let show_reply = s
        .last_answer
        .is_some_and(|t| t.elapsed() < Duration::from_secs(12))
        && !s.listening
        && !s.transcribing
        && !s.approvals.contains(&true)
        && s.view.error.is_empty();
    let label = if !s.view.captions {
        ""
    } else if show_reply {
        &s.caption
    } else {
        match s.phase() {
            "listening" => "Listening",
            "attention" if !s.view.transcript.is_empty() => "Review your words in Dive",
            "attention" => "I have a question in T3 Code",
            "thinking" if s.transcribing => "Transcribing",
            "thinking" => "Thinking",
            "working" => "Working",
            "error" => "Check Dive for details",
            _ => "",
        }
    };
    let level = (s.view.level * 100.).round() / 100.;
    let label = if s.view.paused {
        "Paused while you dictate".to_string()
    } else if s.view.continuous {
        if label.is_empty() || label == "Listening" {
            "Mic on".to_string()
        } else {
            format!("Mic on · {label}")
        }
    } else {
        label.to_owned()
    };
    let card = if s.view.captions && show_reply && s.view.reply.is_empty() {
        s.view.messages.last().and_then(|m| m.card.as_ref())
    } else {
        None
    };
    let msg = json!({"state":s.phase(),"level":level,"label":label.chars().take(400).collect::<String>(),"card":card});
    format!("{msg}\n")
}

async fn draw(app: &AppHandle, d: &Dive, epoch: u64) -> Option<()> {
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
        let (mut json, listening) = {
            let s = d.lock();
            if !s.live(epoch) {
                return None;
            }
            (cue(&s), s.listening || s.hearing)
        };
        if let Some(frame) = app
            .try_state::<delulu_daemon::assistant::Assistant>()
            .and_then(|a| a.drawing())
        {
            if frame.len() + json.len() < 64000 {
                json.truncate(json.len() - 2);
                json.push_str(&format!(",\"drawing\":\"{frame}\"}}\n"));
            }
        }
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
    draw(&app, &d, epoch).await;
    let voice = {
        let mut s = d.lock();
        if !s.live(epoch) {
            return;
        }
        let lost = s.view.overlay;
        s.view.overlay = false;
        if lost && (s.listening || s.view.continuous || s.view.paused) {
            s.view.error = "The desktop pearl closed. Recording stopped.".into();
            s.clear_audio()
        } else {
            None
        }
    };
    cancel(&app, voice);
}

pub(super) fn answer(s: &mut State, text: &str) {
    s.last_answer = Some(Instant::now());
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    s.caption = if line.chars().count() > 160 {
        let start: String = line.chars().take(156).collect();
        format!(
            "{}…",
            start
                .rsplit_once(' ')
                .map_or(start.as_str(), |(part, _)| part)
        )
    } else {
        line
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_visual_replies_stay_visible_while_listening() {
        let mut s = State::default();
        s.view.active = true;
        s.view.continuous = true;
        s.view.captions = true;
        s.hearing = true;
        answer(&mut s, &"Hello 🌊 ".repeat(100));
        let v: serde_json::Value = serde_json::from_str(&cue(&s)).unwrap();
        let text = v["label"].as_str().unwrap();
        assert!(
            text.starts_with("Mic on · Hello") && text.ends_with('…') && text.chars().count() < 170
        );
        assert_eq!(v["state"], "listening");
        s.view.captions = false;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&cue(&s)).unwrap()["label"],
            "Mic on"
        );
    }
    #[test]
    fn listening_resumes_after_dictation_unless_it_was_stopped() {
        let mut s = State::default();
        s.view.active = true;
        s.view.continuous = true;
        s.clear_audio();
        let (epoch, id) = pause(&mut s).unwrap();
        assert!(waiting(&s, epoch, id) && !s.view.continuous);
        // A second dictation replaces the first wait.
        let next = pause(&mut s).unwrap();
        assert!(!waiting(&s, epoch, id) && waiting(&s, next.0, next.1));
        s.clear_audio();
        assert!(!waiting(&s, next.0, next.1));
        let (epoch, id) = pause(&mut s).unwrap();
        s.reset();
        assert!(!waiting(&s, epoch, id));
        assert!(pause(&mut s).is_none());
    }
}
