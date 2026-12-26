use super::*;
use delulu_dive::{prompt, Fault, Launch, Reply, Update};

pub(super) fn detach(d: &Dive, disconnect: bool) -> Result<()> {
    let mut s = d.lock();
    if occupied(&s) {
        return Err("End Dive or wait for T3 to finish.".into());
    }
    s.view.main = None;
    s.view.companion = None;
    s.view.messages.clear();
    s.view.asked.clear();
    s.view.reply.clear();
    s.view.card = None;
    s.last_answer = None;
    s.view.error.clear();
    if disconnect {
        // Cancelling a sign-in keeps an earlier saved one.
        if s.auth.is_none() {
            pairing::forget()?;
            s.view.remembered = false;
            s.view.saved = false;
        }
        s.view.restoring = false;
        s.approval_started = None;
        s.code = None;
        s.retry_at = None;
        if let Some(task) = s.auth.take() {
            task.abort()
        }
        s.view.connecting = false;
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

/// Stop the current job and anything queued behind it. The conversation and
/// live listening carry on.
pub(super) fn halt(app: &AppHandle, d: &Dive) {
    let mut s = d.lock();
    if s.view.busy {
        stop_work(app, &mut s);
        remember(
            &mut s,
            false,
            "I stopped that. Some of it may already be done.",
            None,
        );
    }
}
pub(super) fn queued_runs(s: &mut State) -> Vec<Run> {
    s.lanes[0]
        .drain(..)
        .filter_map(|turn| match turn {
            Turn::Watch(run) => Some(run),
            _ => None,
        })
        .collect()
}
fn stop_work(app: &AppHandle, s: &mut State) {
    stop_pointer(app);
    s.work_id += 1;
    for run in queued_runs(s) {
        if let Some(client) = s.t3.clone() {
            interrupt(app.clone(), client, run)
        }
    }
    s.view.busy = false;
    s.approvals[0] = false;
    if let (Some(run), Some(client)) = (s.runs[0].take(), s.t3.clone()) {
        interrupt(app.clone(), client, run)
    }
}

/// The link of the thread that waits for an answer from the user.
pub(super) fn question(d: &Dive) -> Result<String> {
    let s = d.lock();
    let thread = if s.approvals[1] {
        &s.view.companion
    } else {
        &s.view.main
    };
    let thread = thread.as_ref().ok_or("There is no open question.")?;
    let environment =
        pairing::environment(&s.view.endpoint).ok_or("Open T3 Code to answer the question.")?;
    Ok(format!("t3-thread://v2/{environment}/{thread}"))
}

/// T3 no longer accepts the saved approval. Only a new sign-in can help, so
/// go back to that step instead of failing every request.
fn sign_out(s: &mut State) {
    let _ = pairing::forget();
    s.t3 = None;
    s.lanes = Default::default();
    let v = &mut s.view;
    v.t3 = false;
    v.remembered = false;
    v.saved = false;
    v.profile = None;
    v.providers.clear();
    v.main = None;
    v.companion = None;
}

fn occupied(s: &State) -> bool {
    s.view.busy
        || s.view.companion_busy
        || s.view.continuous
        || s.view.paused
        || s.listening
        || s.transcribing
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

pub(super) fn load(url: &str, providers: &[Provider]) -> Option<Profile> {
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
    if s.view
        .profile
        .as_ref()
        .is_none_or(|old| old.action != profile.action || old.conversation != profile.conversation)
    {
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
    Watch(Run),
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
            Self::Watch(_) => String::new(),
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
    let i = usize::from(!matches!(turn, Turn::Watch(_)));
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

// Initialize the selected worker once, with its own standing instructions.
// Its setup response is never presented as a task result.
async fn prepare(
    app: &AppHandle,
    d: &Dive,
    epoch: u64,
    client: &Arc<Client>,
    profile: &Profile,
) -> Result<String> {
    if let Some(id) = d.lock().view.main.clone() {
        return Ok(id);
    }
    let message=format!("{}\n\nSetup only. Reply Ready and end this turn. Do not use any tools until a task arrives.",prompt::work("delulud"));
    let (run, _) = client
        .launch(
            Launch {
                title: "Delulu · Computer",
                choice: &profile.action,
                message: &message,
            },
            &uuid::Uuid::new_v4().to_string(),
        )
        .await?;
    if !d.update(epoch, |s| s.runs[0] = Some(run.clone())) {
        interrupt(app.clone(), client.clone(), run);
        return Err("Interrupted.".into());
    }
    loop {
        let result = client.wait(&run).await;
        let mut s = d.lock();
        if !s.live(epoch) {
            return Err("Interrupted.".into());
        }
        match result {
            Ok(Update::Working) => continue,
            Ok(Update::Complete(_)) => {
                s.runs[0] = None;
                s.view.main = Some(run.thread.clone());
                s.worker_run = Some(run.clone());
                return Ok(run.thread);
            }
            other => {
                s.runs[0] = None;
                interrupt(app.clone(), client.clone(), run);
                return Err(match other {
                    Err(e) => e.to_string(),
                    Ok(Update::Failed(e)) => e,
                    _ => "Actions could not start.".into(),
                });
            }
        }
    }
}

async fn observe(
    app: &AppHandle,
    d: &Dive,
    epoch: u64,
    work: u64,
    client: &Arc<Client>,
    worker: &str,
    user_turn: bool,
) -> Result<()> {
    let run = client.latest(worker).await?;
    let mut s = d.lock();
    if s.worker_run.as_ref() == Some(&run) {
        return Ok(());
    }
    if !user_turn {
        s.worker_run = Some(run.clone());
        interrupt(app.clone(), client.clone(), run);
        return Err("Unexpected work during a result summary.".into());
    }
    if !current(&s, epoch, 0, work) {
        interrupt(app.clone(), client.clone(), run);
        return Err("Work stopped.".into());
    }
    s.worker_run = Some(run.clone());
    enqueue(app, d, &mut s, Turn::Watch(run));
    Ok(())
}

async fn pump(app: AppHandle, d: Dive, epoch: u64, i: usize, work: u64) {
    let talk = i == 1;
    loop {
        let (client, thread, profile, turn, message) = {
            let mut s = d.lock();
            if !current(&s, epoch, i, work) {
                return;
            }
            let turn = match (&s.t3, &s.view.profile) {
                (Some(_), Some(_)) => s.lanes[i].pop_front(),
                _ => None,
            };
            let Some(turn) = turn else {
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
            let generation = d.lock().work_id;
            let worker = if talk {
                Some(prepare(&app, &d, epoch, &client, &profile).await?)
            } else {
                None
            };
            if !current(&d.lock(), epoch, i, work) {
                if let Turn::Watch(run) = &turn {
                    interrupt(app.clone(), client.clone(), run.clone());
                }
                return Err("Interrupted.".into());
            }
            let run = if let Turn::Watch(run) = &turn {
                run.clone()
            } else if let Some(thread) = thread {
                client.send(&thread, &message, &request).await?
            } else {
                let target = worker.as_deref().ok_or("Missing Actions thread.")?;
                client
                    .launch(
                        Launch {
                            title: "Delulu Dive",
                            choice: &profile.conversation,
                            message: &format!(
                                "{}\nAssigned Actions threadId: {}\n\n{message}",
                                prompt::TALK,
                                json!(target)
                            ),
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
                let update = client.wait(&run).await;
                if let Some(target) = &worker {
                    // Also discover tasks which finish before the acknowledgement.
                    if let Err(e) = observe(
                        &app,
                        &d,
                        epoch,
                        generation,
                        &client,
                        target,
                        matches!(turn, Turn::User(..)),
                    )
                    .await
                    {
                        if !matches!(update, Ok(Update::Working | Update::Approval)) {
                            return Err(format!("Check Actions before retrying. {e}"));
                        }
                    }
                }
                match update {
                    Ok(Update::Complete(text)) => return Ok(text),
                    Ok(Update::Failed(message)) => return Err(message),
                    Ok(update) => {
                        failures = 0;
                        let mut s = d.lock();
                        if current(&s, epoch, i, work) {
                            s.approvals[i] = matches!(update, Update::Approval)
                        }
                    }
                    Err(Fault::Auth) => return Err(Fault::Auth.into()),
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
                if e == Fault::Auth.to_string() {
                    sign_out(&mut s);
                }
                s.view.error = e;
                s.view.continuous = false;
                s.view.paused = false;
                s.hearing = false;
                s.lanes[1].clear();
                continue;
            }
        };
        let reply = turn.interpret(&text);
        if reply.stop {
            stop_work(&app, &mut s);
        } else if reply.task.is_some() {
            s.view.error="Conversation returned a task instead of messaging Actions. Check T3 before retrying.".into();
            continue;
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
        s.lanes[0].push_back(Turn::Watch(Run {
            thread: "w".into(),
            id: "r".into(),
        }));
        assert_eq!(queued_runs(&mut s)[0].id, "r");
        s.work_id += 1;
        assert!(!current(&s, 0, 0, 0));
        assert!(current(&s, 0, 1, 0));
        s.clear_audio();
        s.reset();
        assert!(!s.view.continuous && s.lanes[0].is_empty());
        assert!(!current(&s, 0, 1, 0));
    }
}
