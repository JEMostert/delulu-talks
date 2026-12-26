use super::*;
use delulu_dive::Update;
use tauri_plugin_opener::open_url;

pub(super) fn connect(d: &Dive, url: String) -> Result<()> {
    let mut s = d.lock();
    if s.t3.is_some() || s.auth.is_some() {
        return Err("Disconnect before connecting again.".into());
    }
    let url = delulu_dive::local_endpoint(&url)?;
    s.view.error.clear();
    s.view.endpoint = url.clone();
    s.view.connecting = true;
    let d = d.clone();
    s.auth = Some(
        tokio::spawn(async move {
            let result = delulu_dive::connect(&url, |link| {
                open_url(link, None::<&str>)
                    .map_err(|_| "Could not open T3 authorization in the browser.".into())
            })
            .await;
            let mut s = d.lock();
            if !s
                .auth
                .as_ref()
                .is_some_and(|handle| handle.id() == tokio::task::id())
            {
                return;
            }
            s.auth = None;
            s.view.connecting = false;
            match result {
                Ok(client) => {
                    s.t3 = Some(Arc::new(client));
                    s.view.t3 = true;
                }
                Err(e) => {
                    s.view.endpoint.clear();
                    s.view.error = e
                }
            }
        })
        .abort_handle(),
    );
    Ok(())
}

pub(super) fn detach(d: &Dive, disconnect: bool) -> Result<()> {
    let mut s = d.lock();
    if s.view.busy || s.view.companion_busy {
        return Err("End Dive or wait for T3 to finish.".into());
    }
    s.view.main = None;
    s.view.companion = None;
    s.view.main_reply.clear();
    s.view.companion_reply.clear();
    s.view.error.clear();
    if disconnect {
        if let Some(task) = s.auth.take() {
            task.abort()
        }
        s.view.connecting = false;
        s.view.t3 = false;
        s.view.endpoint.clear();
        if let Some(client) = s.t3.take() {
            tokio::spawn(async move {
                // A just-ended turn can still be waiting for its run ID or
                // its targeted interrupt. Keep the token valid until then.
                for _ in 0..300 {
                    if Arc::strong_count(&client) == 1 {
                        break;
                    }
                    sleep(Duration::from_millis(100)).await;
                }
                client.revoke().await;
            });
        }
    }
    Ok(())
}

pub(super) fn interrupt(app: AppHandle, client: Arc<Client>, run: Run) {
    tauri::async_runtime::spawn(async move {
        if client.interrupt(&run).await.is_err() {
            session(&app).lock().view.error =
                "Could not confirm interruption. Check the Dive thread in T3.".into();
            let _ = app.emit("dive-changed", ());
        }
    });
}

fn reserve(s: &mut State, companion: bool) -> Result<Option<String>> {
    if s.listening || s.transcribing {
        return Err("Finish recording before sending.".into());
    }
    let v = &mut s.view;
    let (busy, thread, reply) = if companion {
        (&mut v.companion_busy, &v.companion, &mut v.companion_reply)
    } else {
        (&mut v.busy, &v.main, &mut v.main_reply)
    };
    if *busy {
        return Err("That thread is already working.".into());
    }
    *busy = true;
    reply.clear();
    Ok(thread.clone())
}

pub(super) fn send(
    app: &AppHandle,
    d: &Dive,
    epoch: u64,
    text: &str,
    companion: bool,
) -> Result<()> {
    let (client, thread) = {
        let mut s = d.lock();
        if !s.live(epoch) {
            return Err("Dive ended.".into());
        }
        let client = s.t3.clone().ok_or("Connect to T3 first.")?;
        let thread = reserve(&mut s, companion)?;
        s.view.error.clear();
        s.view.transcript.clear();
        s.view.asked = text.into();
        (client, thread)
    };
    let app = app.clone();
    let d = d.clone();
    let text = text.to_string();
    let i = usize::from(companion);
    tokio::spawn(async move {
        let result = async {
            let counts = if companion {
                let v = local::list(&app).await?;
                let counts = local::counts(&v)?;
                let s = d.lock();
                let main = if s.approvals[0] {
                    "awaiting review"
                } else if s.view.busy {
                    "working"
                } else {
                    "idle"
                };
                format!("{counts}. Main thread status: {main}")
            } else {
                String::new()
            };
            if !d.lock().live(epoch) {
                return Err("Dive ended.".into());
            }
            // Mutating requests are never retried. A delayed launch response
            // still carries the exact run to interrupt if the user ended Dive.
            let run = client
                .send(thread.as_deref(), companion, &text, &counts)
                .await?;
            if !d.update(epoch, |s| {
                if companion {
                    s.view.companion = Some(run.thread.clone())
                } else {
                    s.view.main = Some(run.thread.clone())
                }
                s.runs[i] = Some(run.clone());
            }) {
                interrupt(app.clone(), client.clone(), run);
                return Err("Dive ended.".into());
            }
            let mut errors = 0;
            loop {
                if !d.lock().live(epoch) {
                    return Err("Dive ended.".into());
                }
                match client.update(&run).await {
                    Ok(Update::Complete(text)) => return Ok(text),
                    Ok(Update::Failed(message)) => return Err(message),
                    Ok(update) => {
                        errors = 0;
                        d.update(epoch, |s| {
                            s.approvals[i] = matches!(update, Update::Approval)
                        });
                    }
                    Err(e) => {
                        errors += 1;
                        if errors >= 3 {
                            if d.lock().live(epoch) {
                                interrupt(app.clone(), client.clone(), run)
                            }
                            return Err(format!("{e} Lost contact. Check T3 for partial effects."));
                        }
                    }
                }
                sleep(Duration::from_millis(1250)).await;
            }
        }
        .await;
        d.update(epoch, |s| {
            s.runs[i] = None;
            s.approvals[i] = false;
            if companion {
                s.view.companion_busy = false
            } else {
                s.view.busy = false
            }
            match result {
                Ok(answer) => {
                    media::answer(&app, &d, s, &answer);
                    if companion {
                        s.view.companion_reply = answer
                    } else {
                        s.view.main_reply = answer
                    }
                }
                Err(message) => s.view.error = message,
            }
        });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn threads_are_independent_and_late_results_expire() {
        let d = Dive::default();
        {
            let mut s = d.lock();
            s.view.active = true;
            s.view.main = Some("main".into());
            assert_eq!(reserve(&mut s, false).unwrap().as_deref(), Some("main"));
            assert!(reserve(&mut s, false).is_err());
            assert_eq!(reserve(&mut s, true).unwrap(), None);
            assert!(s.view.busy && s.view.companion_busy);
            s.approvals[1] = true;
            assert_eq!(s.phase(), "attention");
            assert!(s.snapshot().companion_approval);
            s.view.transcript = "private".into();
            s.reset();
            assert!(s.view.transcript.is_empty());
            assert_eq!(s.phase(), "off");
            assert!(s.view.main.is_some());
            s.view.active = true;
        }
        assert!(!d.update(0, |_| panic!("expired turn updated new session")));
        detach(&d, false).unwrap();
        assert!(d.lock().view.main.is_none());
    }
}
