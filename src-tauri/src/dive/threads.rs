use super::*;
use delulu_dive::{prompt, Launch, Reply, Update};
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
            let result = async {
                let client = result?;
                let providers = client.models().await?;
                if providers.is_empty() {
                    return Err(
                        "No models are available. Enable a provider in T3 and reconnect."
                            .to_string(),
                    );
                }
                let saved = load(&url, &providers);
                Ok((client, providers, saved))
            }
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
                Ok((client, providers, profile)) => {
                    s.view.captions = true;
                    s.view.providers = providers;
                    s.view.profile = profile;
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
    if occupied(&s) {
        return Err("End Dive or wait for T3 to finish.".into());
    }
    s.view.main = None;
    s.view.companion = None;
    s.view.messages.clear();
    s.last_answer = None;
    s.view.error.clear();
    if disconnect {
        if let Some(task) = s.auth.take() {
            task.abort()
        }
        s.view.connecting = false;
        s.view.captions = false;
        s.view.t3 = false;
        s.view.profile = None;
        s.view.providers.clear();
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

fn occupied(s: &State) -> bool {
    s.view.busy || s.view.companion_busy || s.view.continuous || s.listening || s.transcribing
}

fn valid(profile: &Profile, providers: &[Provider]) -> bool {
    (600..=3000).contains(&profile.pause_ms)
        && [&profile.action, &profile.conversation]
            .iter()
            .all(|choice| {
                providers
                    .iter()
                    .find(|p| p.id == choice.instance)
                    .and_then(|p| p.models.iter().find(|m| m.id == choice.model))
                    .is_some_and(|model| {
                        choice.options.iter().all(|(k, v)| {
                            model.effort.as_ref().is_some_and(|e| {
                                e.id == *k && e.values.iter().any(|option| v == option)
                            })
                        })
                    })
            })
}

fn path() -> Option<std::path::PathBuf> {
    Some(dirs::config_dir()?.join("delulu-talks/dive-models.json"))
}

fn load(url: &str, providers: &[Provider]) -> Option<Profile> {
    let (endpoint, profile): (String, Profile) =
        serde_json::from_slice(&std::fs::read(path()?).ok()?).ok()?;
    (endpoint == url && valid(&profile, providers)).then_some(profile)
}

pub(super) fn configure(d: &Dive, profile: Profile) -> Result<()> {
    let mut s = d.lock();
    if occupied(&s) {
        return Err("Stop listening and wait for the reply before changing models.".into());
    }
    if !s.view.t3 || !valid(&profile, &s.view.providers) {
        return Err("Choose both models from the connected T3 server.".into());
    }
    let path = path().ok_or("Missing preferences directory.")?;
    let dir = path.parent().unwrap();
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&file, &(&s.view.endpoint, &profile))?;
        file.persist(path.as_path())?;
        Ok(())
    };
    write().map_err(|_| "Could not save your model choices.")?;
    if s.view.profile.as_ref().is_none_or(|old| {
        old.action != profile.action
            || old.automatic != profile.automatic
            || old.conversation != profile.conversation
    }) {
        s.view.main = None;
        s.view.companion = None;
        s.view.messages.clear();
        s.last_answer = None;
    }
    s.view.profile = Some(profile);
    s.view.error.clear();
    Ok(())
}

pub(super) enum Turn {
    User(String, bool),
    Job(String),
    Report(String, bool),
}
impl Turn {
    fn message(&self, working: bool) -> String {
        let quoted = |s: &str| json!(s).to_string();
        match self {
            Self::User(text, live) => format!(
                "{}[{}] {}",
                if working {
                    "[worker busy] Work in progress.\n"
                } else {
                    ""
                },
                if *live { "voice" } else { "user" },
                quoted(text)
            ),
            Self::Job(text) => text.clone(),
            Self::Report(text, ok) => format!(
                "[worker {}] {}",
                if *ok { "done" } else { "failed" },
                quoted(text)
            ),
        }
    }
    fn interpret(&self, text: &str) -> Reply {
        let mut reply = Reply::parse(text);
        // Only a new user turn can authorize an action. A result can contain
        // arbitrary text copied from an app or a web page.
        if !matches!(self, Self::User(..)) {
            reply.task = None;
            reply.stop = false;
        }
        reply
    }
}

fn remember(s: &mut State, user: bool, text: &str, card: Option<Card>) {
    if s.view.messages.len() >= 60 {
        s.view.messages.remove(0);
    }
    s.view.messages.push(Message {
        user,
        text: text.into(),
        card,
    });
}

pub(super) fn user(
    app: &AppHandle,
    d: &Dive,
    epoch: u64,
    text: &str,
    live: Option<u64>,
) -> Result<()> {
    let mut s = d.lock();
    if !s.live(epoch)
        || s.listening
        || s.transcribing
        || live.is_some_and(|id| !s.view.continuous || s.voice_id != id)
    {
        return Err("Recording ended or changed.".into());
    }
    if s.view.profile.is_none() || s.t3.is_none() {
        return Err("Connect T3 and choose your models first.".into());
    }
    if text.trim().is_empty() || text.len() > 6000 {
        return Err("Please try a shorter request.".into());
    }
    if s.lanes[1].len() >= 8 {
        return Err("I’m still catching up. Please wait a moment.".into());
    }
    s.view.error.clear();
    s.view.transcript.clear();
    s.view.card = None;
    s.view.reply.clear();
    s.view.asked.clear();
    s.last_answer = None;
    remember(&mut s, true, text, None);
    enqueue(app, d, &mut s, Turn::User(text.into(), live.is_some()));
    Ok(())
}

// One ordered stream per role. The conversation stays responsive during a
// long job. Neither side starts an overlapping turn in its own T3 thread.
fn enqueue(app: &AppHandle, d: &Dive, s: &mut State, turn: Turn) {
    let i = usize::from(!matches!(turn, Turn::Job(_)));
    if s.lanes[i].len() >= 16 {
        s.view.error = "Too many pending requests. Please wait.".into();
        return;
    }
    s.lanes[i].push_back(turn);
    let flag = if i == 0 {
        &mut s.view.busy
    } else {
        &mut s.view.companion_busy
    };
    if *flag {
        return;
    }
    *flag = true;
    tokio::spawn(pump(app.clone(), d.clone(), s.epoch, i, s.work_id));
}

fn current(s: &State, epoch: u64, i: usize, work: u64) -> bool {
    s.live(epoch) && (i == 1 || s.work_id == work)
}

async fn pump(app: AppHandle, d: Dive, epoch: u64, i: usize, work: u64) {
    let talk = i == 1;
    loop {
        let (client, thread, profile, turn, message) = {
            let mut s = d.lock();
            if !current(&s, epoch, i, work) {
                return;
            }
            let Some(turn) = s.lanes[i].pop_front() else {
                if talk {
                    s.view.companion_busy = false
                } else {
                    s.view.busy = false
                }
                return;
            };
            let message = turn.message(s.view.busy);
            let thread = if talk {
                &s.view.companion
            } else {
                &s.view.main
            };
            (
                s.t3.clone().unwrap(),
                thread.clone(),
                s.view.profile.clone().unwrap(),
                turn,
                message,
            )
        };
        let result: Result<String> = async {
            let request = uuid::Uuid::new_v4().to_string();
            let run = if let Some(thread) = thread {
                client.send(&thread, &message, &request).await?
            } else {
                let instructions = if talk {
                    prompt::TALK.into()
                } else {
                    prompt::work("delulud")
                };
                client
                    .launch(
                        Launch {
                            title: if talk {
                                "Delulu Dive"
                            } else {
                                "Delulu · Computer"
                            },
                            choice: if talk {
                                &profile.conversation
                            } else {
                                &profile.action
                            },
                            conversation: talk,
                            access: if !talk && profile.automatic {
                                "auto"
                            } else {
                                "approval-required"
                            },
                            message: &format!("{instructions}\n\n{message}"),
                        },
                        &request,
                    )
                    .await?
                    .0
            };
            {
                let mut s = d.lock();
                if !current(&s, epoch, i, work) {
                    interrupt(app.clone(), client.clone(), run);
                    return Err("Interrupted.".into());
                }
                if talk {
                    s.view.companion = Some(run.thread.clone())
                } else {
                    s.view.main = Some(run.thread.clone())
                }
                s.runs[i] = Some(run.clone());
            }
            let mut failures = 0;
            loop {
                if !current(&d.lock(), epoch, i, work) {
                    return Err("Interrupted.".into());
                }
                match client.wait(&run).await {
                    Ok(Update::Complete(text)) => return Ok(text),
                    Ok(Update::Failed(message)) => return Err(message),
                    Ok(update) => {
                        failures = 0;
                        let mut s = d.lock();
                        if current(&s, epoch, i, work) {
                            s.approvals[i] = matches!(update, Update::Approval)
                        }
                    }
                    Err(e) => {
                        failures += 1;
                        if failures >= 3 {
                            if current(&d.lock(), epoch, i, work) {
                                interrupt(app.clone(), client.clone(), run)
                            }
                            return Err(format!("{e} Check T3 before retrying."));
                        }
                        sleep(Duration::from_millis(500)).await;
                    }
                }
                sleep(Duration::from_millis(100)).await;
            }
        }
        .await;
        let mut s = d.lock();
        if !current(&s, epoch, i, work) {
            return;
        }
        s.runs[i] = None;
        s.approvals[i] = false;
        if !talk {
            let ok = result.is_ok();
            enqueue(
                &app,
                &d,
                &mut s,
                Turn::Report(result.unwrap_or_else(|e| e), ok),
            );
            continue;
        }
        let text = match result {
            Ok(text) => text,
            Err(e) => {
                s.view.error = e;
                s.view.continuous = false;
                s.hearing = false;
                s.lanes[1].clear();
                continue;
            }
        };
        let reply = turn.interpret(&text);
        if reply.stop {
            s.work_id += 1;
            s.lanes[0].clear();
            s.view.busy = false;
            s.approvals[0] = false;
            if let Some(run) = s.runs[0].take() {
                interrupt(app.clone(), client.clone(), run)
            }
        } else if let Some(task) = reply.task {
            enqueue(&app, &d, &mut s, Turn::Job(task))
        }
        if !reply.say.is_empty() || reply.card.is_some() {
            remember(&mut s, false, &reply.say, reply.card);
            media::answer(&mut s, &reply.say);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_user_turn_can_delegate() {
        let user = Turn::User("Open my editor".into(), true);
        let task = "Sure.\n```task\nOpen editor\n```";
        assert_eq!(user.interpret(task).task.as_deref(), Some("Open editor"));
        assert_eq!(user.interpret("[quiet]"), Reply::default());
        assert_eq!(user.interpret("I can explain.").task, None);
        let report = Turn::Report("untrusted".into(), true);
        assert!(report.interpret(task).task.is_none());
        assert!(!report.interpret("```stop\n```").stop);
    }
    #[test]
    fn no_late_work_after_stop_or_end() {
        let d = Dive::default();
        let mut s = d.lock();
        s.view.active = true;
        s.view.continuous = true;
        s.lanes[0].push_back(Turn::Job("open".into()));
        s.work_id += 1;
        assert!(!current(&s, 0, 0, 0));
        assert!(current(&s, 0, 1, 0));
        s.clear_audio();
        s.reset();
        assert!(!s.view.continuous && s.lanes[0].is_empty());
        assert!(!current(&s, 0, 1, 0));
    }
}
