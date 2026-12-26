//! Single-writer queue. A durable Running record always precedes a worker.
//! Only the worker's exit releases ownership, including after a stop request.
mod run;
pub use run::supervisor;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CAPACITY: usize = 16;
type Reply = Result<Value, String>;
pub type Speech = Arc<dyn Fn(Vec<f32>) -> Result<String, String> + Send + Sync>;
pub type Busy = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List,
    Result {
        id: String,
    },
    Submit {
        job: Job,
        #[serde(default)]
        depends: Vec<String>,
        #[serde(default)]
        trusted: bool,
    },
    Workflow {
        audio: String,
        project: String,
        remember: Option<String>,
        #[serde(default)]
        trusted: bool,
    },
    Forget {
        name: String,
    },
    Workers {
        count: usize,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Cancel {
        id: String,
    },
    Save {
        id: String,
    },
    StopAll,
    Clear,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Job {
    Draft { text: String },
    Editor { text: String },
    Actions { text: String },
    Tests { path: String },
    Transcribe { path: String },
    Extract,
    Report,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Running,
    Paused,
    Blocked,
    Done,
    Failed,
    Cancelled,
    Interrupted,
}
use Status::*;

impl Status {
    fn waiting(self) -> bool {
        matches!(self, Queued | Paused | Blocked)
    }
    fn terminal(self) -> bool {
        !self.waiting() && self != Running
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Task {
    id: String,
    job: Job,
    title: String,
    resource: String,
    status: Status,
    progress: u8,
    created: u64,
    detail: String,
    result: String,
    depends: Vec<String>,
    stopping: Option<Status>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Workflow {
    name: String,
    audio: String,
    project: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    stop_generation: u64,
    workers: usize,
    tasks: Vec<Task>,
    workflows: Vec<Workflow>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            stop_generation: 0,
            workers: 2,
            tasks: vec![],
            workflows: vec![],
        }
    }
}

fn location(path: &str, project: bool) -> Result<String, String> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("Choose an absolute local path.".into());
    }
    let p = p
        .canonicalize()
        .map_err(|e| format!("Cannot open {path}: {e}"))?;
    if project && !p.join("Cargo.toml").is_file() {
        return Err("Select a trusted folder containing Cargo.toml.".into());
    }
    if !project && !p.is_file() {
        return Err("Select a regular WAV file.".into());
    }
    p.into_os_string()
        .into_string()
        .map_err(|_| "Path must be UTF-8.".into())
}

impl State {
    fn add(&mut self, mut job: Job, depends: Vec<String>, trusted: bool) -> Result<String, String> {
        if self.waiting() >= CAPACITY {
            return Err("All 16 waiting places are in use. Cancel a waiting task first.".into());
        }
        if depends.len() > CAPACITY
            || depends
                .iter()
                .any(|id| !self.tasks.iter().any(|t| &t.id == id))
        {
            return Err("Use existing task IDs for dependencies (up to 16).".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let file = format!("draft:{id}");
        let (title, resource) = match &mut job {
            Job::Draft { text } | Job::Editor { text } | Job::Actions { text } => {
                if text.trim().is_empty() || text.len() > 64 * 1024 {
                    return Err("Enter text up to 64 KiB.".into());
                }
                match job {
                    Job::Editor { .. } => ("Write in editor", "editor".into()),
                    Job::Actions { .. } => ("Extract action items", format!("text:{id}")),
                    _ => ("Save draft", file),
                }
            }
            Job::Tests { path } => {
                if !trusted {
                    return Err(
                        "Confirm you trust this project. Cargo executes project code.".into(),
                    );
                }
                *path = location(path, true)?;
                ("Run project tests", format!("cargo:{path}"))
            }
            Job::Transcribe { path } => {
                *path = location(path, false)?;
                ("Transcribe meeting", "speech".into())
            }
            Job::Extract => ("Extract action items", format!("text:{id}")),
            Job::Report => ("Save meeting report", file),
        };
        self.tasks.push(Task {
            id: id.clone(),
            job,
            title: title.into(),
            resource,
            status: Queued,
            progress: 0,
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            detail: "Waiting for a worker".into(),
            result: String::new(),
            depends,
            stopping: None,
        });
        Ok(id)
    }

    fn waiting(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.status.waiting() || t.stopping == Some(Paused))
            .count()
    }
    fn task(&mut self, id: &str) -> Result<&mut Task, String> {
        self.tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| "Unknown task ID.".into())
    }

    fn request(&mut self, r: Request) -> Result<Vec<String>, String> {
        let mut submitted = vec![];
        match r {
            Request::List | Request::Result { .. } => {}
            Request::Submit {
                job: Job::Extract | Job::Report,
                ..
            } => return Err("This step requires a meeting workflow.".into()),
            Request::Submit {
                job,
                depends,
                trusted,
            } => submitted.push(self.add(job, depends, trusted)?),
            Request::Workflow {
                audio,
                project,
                remember,
                trusted,
            } => {
                let a = self.add(
                    Job::Transcribe {
                        path: audio.clone(),
                    },
                    vec![],
                    false,
                )?;
                let b = self.add(
                    Job::Tests {
                        path: project.clone(),
                    },
                    vec![],
                    trusted,
                )?;
                let c = self.add(Job::Extract, vec![a.clone()], false)?;
                let d = self.add(Job::Report, vec![a.clone(), b.clone(), c.clone()], false)?;
                submitted = vec![a, b, c, d];
                if let Some(name) = remember {
                    let name = name.trim().to_owned();
                    if name.is_empty() || name.len() > 96 {
                        return Err("Use a workflow name up to 96 bytes.".into());
                    }
                    self.workflows.retain(|w| w.name != name);
                    if self.workflows.len() >= 32 {
                        return Err("Forget a saved workflow first.".into());
                    }
                    self.workflows.push(Workflow {
                        name,
                        audio,
                        project,
                    });
                }
            }
            Request::Forget { name } => self.workflows.retain(|w| w.name != name),
            Request::Workers { count } if (1..=8).contains(&count) => self.workers = count,
            Request::Workers { .. } => return Err("Choose 1 to 8 workers.".into()),
            Request::Save { id } => {
                if !self.tasks.iter().any(|t| t.id == id && self.can_save(t)) {
                    return Err("This handoff is not ready.".into());
                }
                let task = self.task(&id)?;
                let Job::Editor { text } = &task.job else {
                    return Err("Only editor handoffs can be saved.".into());
                };
                task.job = Job::Draft { text: text.clone() };
                task.status = Queued;
                task.resource = format!("draft:{id}");
                task.title = "Save draft".into();
                submitted.push(id);
            }
            Request::Pause { id } => {
                let full = self.waiting() >= CAPACITY;
                let t = self.task(&id)?;
                if t.stopping.is_some() {
                    return Err("Already stopping.".into());
                }
                if t.status == Running {
                    if !matches!(
                        t.job,
                        Job::Transcribe { .. } | Job::Extract | Job::Actions { .. }
                    ) {
                        return Err("This task may already have side effects. Cancel it and review the result before resubmitting.".into());
                    }
                    if full {
                        return Err("Free a waiting place before pausing this worker.".into());
                    }
                    t.stopping = Some(Paused);
                    t.detail = "Pausing. Resume will restart this read-only step.".into()
                } else if t.status.waiting() {
                    t.status = Paused;
                    t.detail = "Paused".into()
                } else {
                    return Err("Task already finished.".into());
                }
            }
            Request::Resume { id } => {
                let t = self.task(&id)?;
                if t.status != Paused {
                    return Err("Only paused tasks can resume.".into());
                }
                t.status = Queued;
                t.progress = 0;
            }
            Request::Cancel { id } => cancel(self.task(&id)?),
            Request::StopAll => {
                self.stop_generation = self.stop_generation.wrapping_add(1);
                self.tasks.iter_mut().for_each(cancel)
            }
            Request::Clear => self.prune(0),
        }
        Ok(submitted)
    }

    // Keep dependency results for pending descendants, even when clearing history.
    fn prune(&mut self, keep: usize) {
        let required: std::collections::HashSet<_> = self
            .tasks
            .iter()
            .filter(|t| !t.status.terminal())
            .flat_map(|t| t.depends.iter().cloned())
            .collect();
        let remove = self
            .tasks
            .iter()
            .filter(|t| t.status.terminal() && !required.contains(&t.id))
            .count()
            .saturating_sub(keep);
        let mut left = remove;
        self.tasks.retain(|t| {
            if left > 0 && t.status.terminal() && !required.contains(&t.id) {
                left -= 1;
                false
            } else {
                true
            }
        });
    }

    // Edges only point to earlier rows. A single FIFO pass resolves eligibility
    // and skips busy resources without head-of-line blocking.
    fn schedule(&mut self) -> Vec<Task> {
        let mut slots = self
            .workers
            .saturating_sub(self.tasks.iter().filter(|t| t.status == Running).count());
        let mut owners: std::collections::HashSet<_> = self
            .tasks
            .iter()
            .filter(|t| t.status == Running)
            .map(|t| t.resource.clone())
            .collect();
        let mut start = vec![];
        for i in 0..self.tasks.len() {
            let (before, tail) = self.tasks.split_at_mut(i);
            let task = &mut tail[0];
            if !matches!(task.status, Queued | Blocked) {
                continue;
            }
            let unmet = task
                .depends
                .iter()
                .filter_map(|id| before.iter().find(|t| t.id == *id))
                .find(|t| t.status != Done);
            if let Some(dep) = unmet {
                task.status = Blocked;
                task.detail = if dep.status.terminal() {
                    format!(
                        "{} did not succeed. Cancel this step and resubmit after review.",
                        dep.title
                    )
                } else {
                    format!("Waiting for {}", dep.title)
                };
            } else if matches!(task.job, Job::Editor { .. }) {
                task.status = Blocked;
                task.detail =
                    "Independent editor input is unavailable. Save a private draft instead.".into();
            } else if owners.contains(&task.resource) {
                task.status = Blocked;
                task.detail = "Another task owns this resource.".into();
            } else if slots == 0 {
                task.status = Queued;
                task.detail = "Waiting for a worker".into();
            } else {
                slots -= 1;
                owners.insert(task.resource.clone());
                task.status = Running;
                task.detail = "Working".into();
                task.progress = 1;
                start.push(task.clone());
            }
        }
        start
    }

    fn can_save(&self, t: &Task) -> bool {
        t.status == Blocked
            && matches!(t.job, Job::Editor { .. })
            && t.depends
                .iter()
                .all(|id| self.tasks.iter().any(|d| &d.id == id && d.status == Done))
    }
    fn snapshot(&self, submitted: Vec<String>) -> Value {
        let waiting = self.waiting();
        let tasks: Vec<_> = self
            .tasks
            .iter()
            .rev()
            .map(|t| {
                let kind = match t.job {
                    Job::Draft { .. } => "draft",
                    Job::Editor { .. } => "editor",
                    Job::Tests { .. } => "tests",
                    Job::Transcribe { .. } => "transcribe",
                    Job::Actions { .. } | Job::Extract => "actions",
                    Job::Report => "report",
                };
                let read_only = matches!(
                    t.job,
                    Job::Transcribe { .. } | Job::Extract | Job::Actions { .. }
                );
                let can_pause = t.stopping.is_none()
                    && (matches!(t.status, Queued | Blocked)
                        || (t.status == Running && read_only && waiting < CAPACITY));
                let result = preview(&t.result);
                let detail = preview(&t.detail);
                json!({
                    "truncated":result!=t.result || detail!=t.detail,
                    "canPause":can_pause,"stopping":t.stopping.is_some(),"canSave":self.can_save(t),
                    "id":t.id,"title":t.title,"kind":kind,"status":t.status,
                    "progress":t.progress,"detail":detail,"resource":t.resource,
                    "created":t.created,"depends":t.depends,"result":result
                })
            })
            .collect();
        let mut snapshot = json!({
            "stopGeneration":self.stop_generation,"workers":self.workers,
            "waiting":waiting,"capacity":CAPACITY,
            "workflows":self.workflows,"submitted":submitted
        });
        // json! serializes nested values again. Move the finished rows in.
        snapshot["tasks"] = Value::Array(tasks);
        snapshot
    }
}

// Bound list responses. Fetch the complete output only on request.
fn preview(text: &str) -> &str {
    &text[..text.floor_char_boundary(2048)]
}

fn cancel(t: &mut Task) {
    if t.status == Running {
        t.stopping = Some(Cancelled);
        t.detail = "Stopping. Review any partial effects.".into()
    } else if t.status.waiting() {
        t.status = Cancelled;
        t.detail = "Cancelled before execution".into()
    }
}

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
struct Inner {
    state: State,
    owners: HashMap<String, Arc<AtomicBool>>,
    _lock: File,
    fault: Option<String>,
}
struct Shared {
    dir: PathBuf,
    inner: Mutex<Inner>,
    speech: Speech,
    busy: Busy,
}
#[derive(Clone)]
pub struct Queue(Arc<Shared>);

impl Queue {
    pub fn open(dir: PathBuf, speech: Speech, busy: Busy) -> Result<Self, String> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(err)?;
        let meta = dir.symlink_metadata().map_err(err)?;
        if !meta.is_dir()
            || meta.permissions().mode() & 0o077 != 0
            || meta.uid() != unsafe { libc::geteuid() }
        {
            return Err("Assistant needs a private, user-owned data directory.".into());
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("owner"))
            .map_err(err)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("Another process owns this task queue.".into());
        }
        let mut state: State = match File::open(dir.join("queue.json")) {
            // serde_json reads a byte at a time. Buffer the file so a long
            // meeting history doesn't turn into millions of system calls.
            Ok(f) => serde_json::from_reader(BufReader::new(f)).map_err(err)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(err(e)),
        };
        let mut recovered = false;
        for t in &mut state.tasks {
            if t.status == Running {
                recovered = true;
                t.status = Interrupted;
                t.stopping = None;
                t.detail =
                    "Stopped unexpectedly. Check for partial effects before submitting again."
                        .into();
                if matches!(t.job, Job::Draft { .. } | Job::Report) {
                    t.result = dir.join(format!("{}.md", t.id)).display().to_string()
                }
            } else if matches!(t.status, Queued | Blocked) {
                recovered = true;
                t.status = Paused;
                t.detail = "Review and resume after restart.".into();
            }
        }
        if recovered {
            persist(&dir, &state)?
        }
        Ok(Self(Arc::new(Shared {
            dir,
            speech,
            busy,
            inner: Mutex::new(Inner {
                state,
                owners: HashMap::new(),
                _lock: lock,
                fault: None,
            }),
        })))
    }
    pub fn call(&self, value: Value) -> Reply {
        let r: Request = serde_json::from_value(value).map_err(err)?;
        let mut inner = self.0.inner.lock().map_err(err)?;
        if matches!(r, Request::StopAll) {
            for flag in inner.owners.values() {
                flag.store(true, Ordering::Release)
            }
        }
        if let Some(e) = &inner.fault {
            return Err(e.clone());
        }
        if let Request::Result { id } = &r {
            let task = inner.state.task(id)?;
            return Ok(json!({"result":task.result,"detail":task.detail}));
        }
        if matches!(r, Request::List) {
            return Ok(inner.state.snapshot(vec![]));
        }
        let mut next = inner.state.clone();
        let submitted = next.request(r)?;
        self.commit(&mut inner, next)?;
        Ok(inner.state.snapshot(submitted))
    }
    fn commit(&self, inner: &mut Inner, mut next: State) -> Result<(), String> {
        next.prune(100);
        let start = next.schedule();
        if let Err(e) = persist(&self.0.dir, &next) {
            for flag in inner.owners.values() {
                flag.store(true, Ordering::Release)
            }
            inner.fault = Some(format!(
                "Cannot save the queue. Workers stopped. Restart after checking storage. {e}"
            ));
            return Err(e);
        }
        inner.state = next;
        for task in &inner.state.tasks {
            if task.stopping.is_some() {
                if let Some(flag) = inner.owners.get(&task.id) {
                    flag.store(true, Ordering::Release)
                }
            }
        }
        for task in start {
            let flag = Arc::new(AtomicBool::new(false));
            let id = task.id.clone();
            inner.owners.insert(id.clone(), flag.clone());
            let inputs = task
                .depends
                .iter()
                .filter_map(|dep| {
                    inner
                        .state
                        .tasks
                        .iter()
                        .find(|t| t.id == *dep)
                        .map(|t| t.result.clone())
                })
                .collect::<Vec<_>>();
            let queue = self.clone();
            let spawn = std::thread::Builder::new()
                .name("assistant".into())
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run::execute(&queue, &task, &inputs, &flag)
                    }))
                    .unwrap_or_else(|_| {
                        Err("Worker stopped unexpectedly. Review partial effects.".into())
                    });
                    queue.finish(&task.id, result);
                });
            if let Err(e) = spawn {
                inner.owners.remove(&id);
                let t = inner.state.task(&id)?;
                t.status = Failed;
                t.detail = err(e);
                persist(&self.0.dir, &inner.state)?;
            }
        }
        Ok(())
    }
    fn progress(&self, id: &str, progress: u8, detail: &str) {
        if let Ok(mut inner) = self.0.inner.lock() {
            if let Ok(t) = inner.state.task(id) {
                if t.stopping.is_none() {
                    t.progress = progress;
                    t.detail = detail.into()
                }
            }
        }
    }
    fn finish(&self, id: &str, outcome: Result<(String, String), String>) {
        let Ok(mut inner) = self.0.inner.lock() else {
            return;
        };
        inner.owners.remove(id);
        if inner.fault.is_some() {
            return;
        }
        let mut next = inner.state.clone();
        let Ok(t) = next.task(id) else { return };
        let stopped = t.stopping.take();
        match outcome {
            Ok((result, detail)) => {
                t.status = Done;
                t.result = result;
                t.progress = 100;
                t.detail = detail;
            }
            Err(message) => {
                t.status = stopped.unwrap_or(Failed);
                t.detail = match stopped {
                    Some(Paused) => "Paused. Resume to restart this read-only step.".into(),
                    Some(Cancelled) => "Cancelled. Check for any partial effects.".into(),
                    _ => message,
                }
            }
        }
        if self.commit(&mut inner, next).is_err() {
            eprintln!("Assistant stopped after a storage failure")
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn persist(dir: &Path, state: &State) -> Result<(), String> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
    {
        let mut writer = BufWriter::new(&mut tmp);
        serde_json::to_writer(&mut writer, state).map_err(err)?;
        writer.flush().map_err(err)?;
    }
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(dir.join("queue.json")).map_err(err)?;
    File::open(dir).and_then(|d| d.sync_all()).map_err(err)
}

#[cfg(test)]
mod tests;
