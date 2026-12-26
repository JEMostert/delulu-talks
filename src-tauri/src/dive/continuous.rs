//! Capture and recognition run independently. A slow model never stalls the
//! device callback, and stale transcripts cannot cross microphone sessions.
use super::*;
use delulu_audio::conversation::{capture, Gate};
use delulu_daemon::assistant as service;

fn valid(s: &State, epoch: u64, id: u64) -> bool {
    s.live(epoch) && s.view.continuous && s.voice_id == id && s.view.overlay
}
fn fail(d: &Dive, epoch: u64, id: u64, message: String) {
    d.update(epoch, |s| {
        if valid(s, epoch, id) {
            s.clear_audio();
            s.view.error = message;
        }
    });
}
fn gate(s: &mut State, epoch: u64, id: u64, rms: f32, talking: bool) -> Gate {
    if !valid(s, epoch, id) {
        return Gate::Stop;
    }
    s.hearing = talking;
    s.view.level = delulu_overlay::audible_level(rms);
    Gate::Listen
}

pub(super) fn start(app: &AppHandle, d: &Dive, epoch: u64) -> Result<()> {
    if !assistant::idle(app) {
        return Err("Wait for Talks to be ready.".into());
    }
    let (id, pause) = {
        let mut s = d.lock();
        if !s.live(epoch) || s.listening || s.transcribing || s.view.continuous {
            return Err("Finish the current recording first.".into());
        }
        if !s.view.overlay {
            return Err("The desktop pearl could not open, so Dive cannot keep listening. Record once instead.".into());
        }
        let pause = s
            .view
            .profile
            .as_ref()
            .ok_or("Connect T3 and choose both models first.")?
            .pause_ms;
        s.view.error.clear();
        s.view.transcript.clear();
        s.view.continuous = true;
        s.view.paused = false;
        s.voice_id += 1;
        (s.voice_id, pause)
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(3);
    let mic = d.clone();
    tokio::task::spawn_blocking(move || {
        if !valid(&mic.lock(), epoch, id) {
            return;
        }
        let result = capture(
            service::settings().microphone.as_deref(),
            pause,
            |rms, talking| gate(&mut mic.lock(), epoch, id, rms, talking),
            |samples| {
                if tx.try_send(samples).is_err() {
                    fail(
                        &mic,
                        epoch,
                        id,
                        "Speech recognition fell behind. Listening stopped.".into(),
                    );
                    return false;
                }
                true
            },
        );
        if let Err(e) = result {
            fail(&mic, epoch, id, e.to_string())
        }
    });
    let app = app.clone();
    let d = d.clone();
    let recognize = service::speech(
        app.try_state::<crate::state::Shell>()
            .map(|s| s.engine.clone()),
    );
    tokio::spawn(async move {
        while let Some(samples) = rx.recv().await {
            if !valid(&d.lock(), epoch, id) {
                break;
            }
            let stt = recognize.clone();
            let text = tokio::task::spawn_blocking(move || stt(samples))
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| v);
            let result = text.and_then(|text| {
                let text = text.trim();
                if text.is_empty() {
                    return Ok(());
                }
                threads::user(&app, &d, epoch, text, Some(id))
            });
            if let Err(e) = result {
                fail(&d, epoch, id, e);
                break;
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_change_and_overlay_loss_block_audio() {
        let mut s = State::default();
        s.view.active = true;
        s.view.overlay = true;
        s.view.continuous = true;
        assert!(matches!(gate(&mut s, 0, 0, 0.2, true), Gate::Listen));
        assert!(matches!(gate(&mut s, 0, 1, 0.2, true), Gate::Stop));
        s.view.overlay = false;
        assert!(matches!(gate(&mut s, 0, 0, 0.2, true), Gate::Stop));
    }
}
