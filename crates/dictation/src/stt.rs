//! Speech to text for dictation: one `delulu-engine stt` worker process, driven from
//! a dedicated thread. Loading and transcribing block for seconds, and the worker
//! keeps ggml, Vulkan and ONNX Runtime out of the app and the daemon, so a GPU driver
//! crash ends the worker, not the hotkey.
//!
//! The thread speaks the worker protocol (`delulu_proto::worker`). When the worker
//! dies (a crash, `kill -9`) or stops answering, the dictation in flight fails with an
//! error, and a new worker loads the same model again, so the next dictation works.
use delulu_proto::worker::{
    AudioHeader, AudioSource, FromWorker, JobPayload, JobResult, Lane, ModelRef, Role, SttPrompt,
    ToWorker, WorkerErrorKind, WORKER_PROTOCOL_VERSION,
};
use delulu_stt::{Language, Prompt, Transcript};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub enum EngineJob {
    Load(String),
    /// Samples, language setting, model-specific speech hints.
    Transcribe(
        Vec<f32>,
        Language,
        Option<Prompt>,
        tokio::sync::oneshot::Sender<Result<Transcript, String>>,
    ),
}

/// What the engine thread needs from the process that runs it.
pub trait EngineHost: Send + 'static {
    fn models_dir(&self) -> PathBuf;
    /// Runs on the engine thread just before a requested model loads, to free the GPU
    /// for it. Not before a reload after a crash: the dead worker's memory is free.
    fn before_load(&self);
    /// A load finished: the compute backend, or why it failed.
    fn loaded(&self, id: String, result: Result<String, String>);
    /// The worker stopped by itself and a new one loaded model `id` again: the compute
    /// backend, or why it could not. Called after the dictation in flight, if any, got
    /// its error. After an error the model stays chosen: the engine thread tries again
    /// after `recovery_retry`, or sooner when a dictation comes in.
    fn recovered(&self, id: String, result: Result<String, String>) {
        self.loaded(id, result);
    }
    /// The `delulu-engine` binary.
    fn engine(&self) -> Option<PathBuf> {
        delulu_cleanup::helper_path()
    }
    /// How long a clip of `audio` may take before the worker counts as hung. Generous:
    /// on a machine without a usable GPU, Whisper runs slower than real time.
    fn job_timeout(&self, audio: Duration) -> Duration {
        Duration::from_secs(120) + audio * 3
    }
    /// How long after a failed recovery the engine thread tries again by itself.
    fn recovery_retry(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// The model to load: the selected one, or else any downloaded one, so dictation
/// keeps working while a newly picked model is still downloading.
pub fn ready_model(dir: &Path, selected: &str) -> Option<String> {
    std::iter::once(selected)
        .chain(delulu_stt::models().iter().map(|m| m.id))
        .find(|id| delulu_stt::is_downloaded(dir, id))
        .map(str::to_string)
}

pub const NOT_INSTALLED: &str = "The speech engine (delulu-engine) is not installed";
const STOPPED: &str = "The speech engine stopped unexpectedly; it is restarting";
const HUNG: &str = "The speech engine stopped responding; it is restarting";
/// The first load after an engine upgrade compiles the GPU shaders.
const LOAD_TIMEOUT: Duration = Duration::from_secs(180);
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// A worker that dies this often within `CRASH_WINDOW` is not started again until
/// `recovery_retry` has passed or a dictation asks for it.
const MAX_CRASHES: usize = 5;
const CRASH_WINDOW: Duration = Duration::from_secs(60);
/// Samples per `audio` frame (1 MiB).
const FRAME_SAMPLES: usize = 256 * 1024;
const RATE: u32 = 16_000;

/// Runs jobs until every sender is gone.
pub fn engine_thread(host: impl EngineHost, rx: Receiver<EngineJob>) {
    let (tx, events) = mpsc::channel();
    let jobs = tx.clone();
    let forward = std::thread::Builder::new()
        .name("stt-jobs".into())
        .spawn(move || {
            for job in rx {
                if jobs.send(Event::Job(job)).is_err() {
                    return;
                }
            }
            let _ = jobs.send(Event::Closed);
        });
    if let Err(e) = forward {
        eprintln!("stt: could not start the job thread: {e}");
        return;
    }
    let mut client = Client {
        host,
        tx,
        events,
        backlog: VecDeque::new(),
        worker: None,
        model: None,
        next_job: 1,
        next_gen: 1,
        crashes: VecDeque::new(),
        retry_at: None,
        closed: false,
    };
    client.run();
}

enum Event {
    Job(EngineJob),
    /// Every job sender is gone.
    Closed,
    /// From the worker of generation `gen`.
    Worker {
        gen: u64,
        message: WorkerMessage,
    },
}

enum WorkerMessage {
    Line(FromWorker),
    Exited,
}

/// Transfer the recording to the writer intact. The engine thread can watch
/// cancellation, exits and the job deadline even while the worker pipe is full.
enum Input {
    Line(Vec<u8>),
    Audio { id: u64, samples: Vec<f32> },
}

impl Input {
    fn write_to(self, output: &mut impl Write) -> std::io::Result<()> {
        match self {
            Self::Line(line) => output.write_all(&line)?,
            Self::Audio { id, samples } => write_audio(output, id, &samples)?,
        }
        output.flush()
    }
}

fn write_audio(output: &mut impl Write, id: u64, samples: &[f32]) -> std::io::Result<()> {
    // Reuse a single JSON buffer, then borrow the PCM from its original
    // allocation. Even a zero-length clip needs one final frame.
    let mut line = Vec::with_capacity(128);
    let mut remaining = samples;
    for seq in 0.. {
        let (chunk, rest) = remaining.split_at(remaining.len().min(FRAME_SAMPLES));
        let header = ToWorker::Audio(AudioHeader {
            id,
            seq,
            rate: RATE,
            bytes: std::mem::size_of_val(chunk) as u32,
            last: rest.is_empty(),
        });
        line.clear();
        serde_json::to_writer(&mut line, &header)?;
        line.push(b'\n');
        output.write_all(&line)?;
        #[cfg(target_endian = "little")]
        output.write_all(bytemuck::cast_slice(chunk))?;
        #[cfg(target_endian = "big")]
        {
            let bytes: Vec<u8> = chunk.iter().flat_map(|x| x.to_le_bytes()).collect();
            output.write_all(&bytes)?;
        }
        if rest.is_empty() {
            break;
        }
        remaining = rest;
    }
    Ok(())
}

/// A running worker. Dropping it kills and reaps the process.
struct Worker {
    child: Child,
    gen: u64,
    /// To the writer thread; closing it closes the worker's stdin.
    input: Option<Sender<Input>>,
    /// The model it has loaded.
    loaded: Option<String>,
}

impl Worker {
    /// Starts `engine stt`. The engine thread lives as long as the process, so the
    /// parent-death signal (which follows the forking thread) fires only when the
    /// process ends.
    fn spawn(engine: &Path, gen: u64, events: Sender<Event>) -> std::io::Result<Self> {
        let mut command = Command::new(engine);
        command
            .arg("stt")
            // A ggml crash would otherwise attach gdb and hang instead of exiting.
            .env("GGML_NO_BACKTRACE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                #[cfg(target_os = "linux")]
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // The parent died before prctl took effect.
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("worker pipes missing"));
        };
        let (input, writes) = mpsc::channel::<Input>();
        std::thread::spawn(move || {
            let mut stdin = stdin;
            for input in writes {
                if input.write_to(&mut stdin).is_err() {
                    return;
                }
            }
        });
        std::thread::spawn(move || read_worker(stdout, gen, events));
        Ok(Self {
            child,
            gen,
            input: Some(input),
            loaded: None,
        })
    }

    fn send(&self, message: &ToWorker) {
        let mut line = serde_json::to_vec(message).expect("serialize");
        line.push(b'\n');
        self.write(Input::Line(line));
    }

    fn write(&self, message: Input) {
        if let Some(input) = &self.input {
            // A dead writer means a dead worker; its exit arrives as an event.
            let _ = input.send(message);
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Forwards the worker's lines until its stdout closes, which is how its exit shows.
fn read_worker(stdout: impl Read, gen: u64, events: Sender<Event>) {
    let mut stdout = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        match stdout.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<FromWorker>(&line) {
            Ok(FromWorker::Audio(header)) => {
                // Not something this role sends; skip its bytes to stay in step.
                let mut skip = (&mut stdout).take(header.bytes as u64);
                if std::io::copy(&mut skip, &mut std::io::sink()).is_err() {
                    break;
                }
            }
            Ok(message) => {
                let message = WorkerMessage::Line(message);
                if events.send(Event::Worker { gen, message }).is_err() {
                    return;
                }
            }
            // Not `{e}`: serde can quote the text it choked on.
            Err(e) => eprintln!(
                "stt: unreadable line from the speech engine ({:?} error at column {})",
                e.classify(),
                e.column()
            ),
        }
    }
    let _ = events.send(Event::Worker {
        gen,
        message: WorkerMessage::Exited,
    });
}

/// What the idle thread wakes up for.
enum Idle {
    Event(Event),
    /// A failed recovery is due to be tried again.
    Retry,
    /// Every event sender is gone.
    Gone,
}

/// How a wait for the worker ended.
enum Wait<T> {
    Got(T),
    /// The worker exited (crashed or was killed).
    Exited,
    TimedOut,
    /// Every job sender is gone: stop.
    Closed,
}

/// How a load attempt ended.
enum Attempt {
    Loaded(String),
    /// The worker answered with an error, or could not start: trying again won't help.
    Failed(String),
    /// The worker died while starting or loading.
    Crashed,
    Closed,
}

struct Client<H> {
    host: H,
    tx: Sender<Event>,
    events: Receiver<Event>,
    /// Jobs that arrived while the thread waited for the worker.
    backlog: VecDeque<EngineJob>,
    worker: Option<Worker>,
    /// The model dictation uses: the last one asked for that loaded.
    model: Option<String>,
    next_job: u64,
    next_gen: u64,
    /// When the worker died by itself lately.
    crashes: VecDeque<Instant>,
    /// When to try a failed recovery again.
    retry_at: Option<Instant>,
    closed: bool,
}

impl<H: EngineHost> Client<H> {
    fn run(&mut self) {
        loop {
            let job = match self.backlog.pop_front() {
                Some(job) => job,
                None if self.closed => break,
                None => match self.next_event() {
                    Idle::Event(Event::Job(job)) => job,
                    Idle::Event(Event::Closed) | Idle::Gone => break,
                    Idle::Event(Event::Worker { gen, message }) => {
                        self.idle_event(gen, message);
                        continue;
                    }
                    // Back to the top: jobs or a close may have come in meanwhile.
                    Idle::Retry => {
                        self.retry_at = None;
                        self.crashes.clear();
                        let _ = self.recover();
                        continue;
                    }
                },
            };
            match job {
                EngineJob::Load(id) => {
                    self.retry_at = None;
                    self.host.before_load();
                    let result = self.load(&id);
                    if result.is_err() {
                        // The old model is gone too: nothing to recover.
                        self.model = None;
                    }
                    self.host.loaded(id, result);
                }
                EngineJob::Transcribe(samples, language, prompt, reply) => {
                    self.transcribe(samples, language, prompt, reply);
                }
            }
        }
        self.shut_down();
    }

    /// The next event while idle, or the moment to try a failed recovery again.
    fn next_event(&mut self) -> Idle {
        let Some(at) = self.retry_at else {
            return self.events.recv().map_or(Idle::Gone, Idle::Event);
        };
        match self
            .events
            .recv_timeout(at.saturating_duration_since(Instant::now()))
        {
            Ok(event) => Idle::Event(event),
            Err(RecvTimeoutError::Timeout) => Idle::Retry,
            Err(RecvTimeoutError::Disconnected) => Idle::Gone,
        }
    }

    fn idle_event(&mut self, gen: u64, message: WorkerMessage) {
        let current = self.worker.as_ref().is_some_and(|w| w.gen == gen);
        if current && matches!(message, WorkerMessage::Exited) {
            eprintln!("stt: the speech engine stopped; starting a new one");
            self.worker = None;
            self.crashed();
            let _ = self.recover();
        }
    }

    /// Note a crash; false when the worker has died too often to start it again now.
    fn crashed(&mut self) -> bool {
        let now = Instant::now();
        self.crashes.push_back(now);
        while self
            .crashes
            .front()
            .is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW)
        {
            self.crashes.pop_front();
        }
        self.crashes.len() < MAX_CRASHES
    }

    /// Loads the model dictation used again in a new worker, after a crash, and reports
    /// it. A failure is tried again after `recovery_retry` (or by the next dictation).
    fn recover(&mut self) -> Result<(), String> {
        let Some(id) = self.model.clone() else {
            return Err("Model is not loaded".into());
        };
        let result = if self.crashes.len() >= MAX_CRASHES {
            Err("The speech engine keeps stopping; it will be started again shortly".into())
        } else {
            self.load(&id)
        };
        let outcome = result.as_ref().map(|_| ()).map_err(String::clone);
        if self.closed {
            return outcome;
        }
        self.retry_at = result
            .is_err()
            .then(|| Instant::now() + self.host.recovery_retry());
        self.host.recovered(id, result);
        outcome
    }

    /// Loads `id` (a speech model of the registry), starting a worker if none runs.
    /// A worker that dies while loading is started again, within the crash limit.
    fn load(&mut self, id: &str) -> Result<String, String> {
        let Some(info) = delulu_stt::model_info(id) else {
            return Err(format!("unknown speech model {id}"));
        };
        let path = self.host.models_dir().join(info.path);
        loop {
            match self.try_load(id, &path) {
                Attempt::Loaded(device) => {
                    self.model = Some(id.to_string());
                    return Ok(device);
                }
                Attempt::Failed(message) => return Err(message),
                Attempt::Closed => return Err("the speech engine was stopped".into()),
                Attempt::Crashed => {
                    self.worker = None;
                    if !self.crashed() {
                        return Err(
                            "The speech engine stopped each time it loaded the model".into()
                        );
                    }
                    eprintln!("stt: the speech engine stopped while loading; starting a new one");
                }
            }
        }
    }

    fn try_load(&mut self, id: &str, path: &Path) -> Attempt {
        if let Err(attempt) = self.ensure_worker() {
            return attempt;
        }
        let worker = self.worker.as_mut().expect("worker");
        worker.loaded = None;
        worker.send(&ToWorker::Load {
            model: ModelRef {
                id: id.to_string(),
                path: path.to_string_lossy().into_owned(),
                extra: Default::default(),
            },
            opts: Default::default(),
        });
        let answer = self.wait(
            Instant::now() + LOAD_TIMEOUT,
            None,
            |message| match message {
                FromWorker::Loaded { device, .. } => Some(Ok(device.unwrap_or_default())),
                FromWorker::Error {
                    id: None, message, ..
                } => Some(Err(message)),
                _ => None,
            },
        );
        match answer {
            Wait::Got(Ok(device)) => {
                if let Some(worker) = &mut self.worker {
                    worker.loaded = Some(id.to_string());
                }
                Attempt::Loaded(device)
            }
            Wait::Got(Err(message)) => Attempt::Failed(message),
            Wait::Exited => Attempt::Crashed,
            Wait::TimedOut => {
                self.worker = None;
                Attempt::Failed("The speech model took too long to load".into())
            }
            Wait::Closed => Attempt::Closed,
        }
    }

    /// Starts a worker and greets it, unless one runs.
    fn ensure_worker(&mut self) -> Result<(), Attempt> {
        if self.worker.is_some() {
            return Ok(());
        }
        let engine = self
            .host
            .engine()
            .ok_or_else(|| Attempt::Failed(NOT_INSTALLED.into()))?;
        let gen = self.next_gen;
        self.next_gen += 1;
        let worker = Worker::spawn(&engine, gen, self.tx.clone()).map_err(|e| {
            Attempt::Failed(format!(
                "Could not start the speech engine ({}): {e}",
                engine.display()
            ))
        })?;
        worker.send(&ToWorker::Hello {
            role: Role::Stt,
            protocol: WORKER_PROTOCOL_VERSION,
        });
        self.worker = Some(worker);
        match self.wait(
            Instant::now() + HELLO_TIMEOUT,
            None,
            |message| match message {
                FromWorker::Ready { .. } => Some(Ok(())),
                FromWorker::Error {
                    id: None, message, ..
                } => Some(Err(message)),
                _ => None,
            },
        ) {
            Wait::Got(Ok(())) => Ok(()),
            Wait::Got(Err(message)) => {
                self.worker = None;
                Err(Attempt::Failed(format!(
                    "The speech engine does not speak this app's protocol: {message}"
                )))
            }
            Wait::Exited => Err(Attempt::Crashed),
            Wait::TimedOut => {
                self.worker = None;
                Err(Attempt::Failed("The speech engine did not start".into()))
            }
            Wait::Closed => Err(Attempt::Closed),
        }
    }

    fn transcribe(
        &mut self,
        samples: Vec<f32>,
        language: Language,
        prompt: Option<Prompt>,
        reply: tokio::sync::oneshot::Sender<Result<Transcript, String>>,
    ) {
        let ready = |client: &Self| {
            client
                .worker
                .as_ref()
                .is_some_and(|w| w.loaded.is_some() && w.loaded == client.model)
        };
        // After a recovery that failed, this dictation tries the engine again.
        if !ready(self) && self.model.is_some() {
            self.crashes.clear();
            if let Err(e) = self.recover() {
                let _ = reply.send(Err(e));
                return;
            }
        }
        if !ready(self) {
            let _ = reply.send(Err("Model is not loaded".into()));
            return;
        }
        let id = self.next_job;
        self.next_job += 1;
        let audio = Duration::from_secs_f64(samples.len() as f64 / RATE as f64);
        let (language, languages) = match language {
            Language::Fixed(code) => (Some(code), Vec::new()),
            Language::Auto(allowed) => (None, allowed),
        };
        let worker = self.worker.as_ref().expect("worker");
        worker.send(&ToWorker::Job {
            id,
            lane: Lane::Dictation,
            payload: JobPayload::Transcribe {
                audio: AudioSource::Frames,
                language,
                languages,
                prompt: prompt.map(|p| SttPrompt {
                    vocabulary: p.vocabulary,
                    terms: p.terms,
                    sentence: p.sentence,
                }),
                stream: false,
            },
        });
        worker.write(Input::Audio { id, samples });
        let deadline = Instant::now() + self.host.job_timeout(audio);
        let answer = self.wait(deadline, Some((id, &reply)), |message| match message {
            FromWorker::Done {
                id: done,
                ms,
                result:
                    JobResult::Transcript {
                        text,
                        language,
                        audio_ms,
                    },
            } if done == id => Some(Ok(Transcript {
                text,
                language,
                audio_ms,
                elapsed_ms: ms,
            })),
            FromWorker::Error {
                id: Some(failed),
                message,
                kind,
            } if failed == id => Some(Err(match kind {
                WorkerErrorKind::Cancelled => "Cancelled".to_string(),
                _ => format!("Speech recognition failed: {message}"),
            })),
            _ => None,
        });
        match answer {
            Wait::Got(result) => {
                let _ = reply.send(result);
            }
            Wait::Exited => {
                eprintln!("stt: the speech engine stopped during a dictation; starting a new one");
                self.worker = None;
                let _ = reply.send(Err(STOPPED.into()));
                self.crashed();
                let _ = self.recover();
            }
            Wait::TimedOut => {
                eprintln!("stt: the speech engine stopped responding; starting a new one");
                self.worker = None;
                let _ = reply.send(Err(HUNG.into()));
                self.crashed();
                let _ = self.recover();
            }
            Wait::Closed => {
                let _ = reply.send(Err("the speech engine was stopped".into()));
            }
        }
    }

    /// Waits for the current worker's message that `pick` takes, keeping jobs that
    /// arrive meanwhile for later. With `job`, asks the worker to cancel that job once
    /// its caller stops waiting for the answer.
    fn wait<T>(
        &mut self,
        deadline: Instant,
        job: Option<(
            u64,
            &tokio::sync::oneshot::Sender<Result<Transcript, String>>,
        )>,
        mut pick: impl FnMut(FromWorker) -> Option<T>,
    ) -> Wait<T> {
        let Some(gen) = self.worker.as_ref().map(|w| w.gen) else {
            return Wait::Exited;
        };
        let mut cancel_sent = false;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Wait::TimedOut;
            }
            let step = (deadline - now).min(Duration::from_millis(200));
            let event = match self.events.recv_timeout(step) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((id, reply)) = job {
                        if !cancel_sent && reply.is_closed() {
                            cancel_sent = true;
                            if let Some(worker) = &self.worker {
                                worker.send(&ToWorker::Cancel { id });
                            }
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Wait::Closed,
            };
            match event {
                Event::Job(job) => self.backlog.push_back(job),
                Event::Closed => {
                    self.closed = true;
                    return Wait::Closed;
                }
                Event::Worker { gen: from, .. } if from != gen => {}
                Event::Worker {
                    message: WorkerMessage::Exited,
                    ..
                } => return Wait::Exited,
                Event::Worker {
                    message: WorkerMessage::Line(line),
                    ..
                } => {
                    if let FromWorker::Error {
                        id: None, message, ..
                    } = &line
                    {
                        eprintln!("stt: the speech engine reported: {message}");
                    }
                    if let Some(value) = pick(line) {
                        return Wait::Got(value);
                    }
                }
            }
        }
    }

    /// Asks the worker to exit, then makes sure it has.
    fn shut_down(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        worker.send(&ToWorker::Shutdown);
        let _ = self.wait(Instant::now() + Duration::from_secs(1), None, |m| {
            matches!(m, FromWorker::Bye).then_some(())
        });
        self.worker = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_frames_keep_every_bit_and_exactly_one_final_header() {
        for len in [0, 1, FRAME_SAMPLES, FRAME_SAMPLES + 1, 2 * FRAME_SAMPLES] {
            let samples: Vec<f32> = (0..len)
                .map(|i| f32::from_bits((i as u32).wrapping_mul(123_456_789)))
                .collect();
            let mut wire = Vec::new();
            write_audio(&mut wire, 42, &samples).unwrap();
            let mut input = wire.as_slice();
            let mut offset = 0;
            let mut seq = 0;
            loop {
                let mut line = String::new();
                input.read_line(&mut line).unwrap();
                let ToWorker::Audio(header) = serde_json::from_str(&line).unwrap() else {
                    panic!("expected an audio header");
                };
                let end = (offset + FRAME_SAMPLES).min(len);
                assert_eq!((header.id, header.rate, header.seq), (42, RATE, seq));
                assert_eq!(header.bytes as usize, 4 * (end - offset));
                assert_eq!(header.last, end == len);
                let (payload, rest) = input.split_at(header.bytes as usize);
                for (bytes, sample) in payload.as_chunks::<4>().0.iter().zip(&samples[offset..end])
                {
                    assert_eq!(*bytes, sample.to_le_bytes());
                }
                if header.last {
                    assert!(rest.is_empty());
                    break;
                }
                input = rest;
                offset = end;
                seq += 1;
            }
        }
    }
}
