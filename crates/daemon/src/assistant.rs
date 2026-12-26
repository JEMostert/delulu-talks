//! Shared by delulud and the in-process server in the default Talks app.
//! No microphone, clipboard, typing or shell method is exposed on this API.
use delulu_computer::Computer;
use delulu_dictation::stt::{self, EngineHost, EngineJob};
use delulu_store::Settings;
pub use delulu_tasks::supervisor;
use delulu_tasks::{Busy, Queue, Speech};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc, OnceLock,
};
use std::time::Duration;

#[derive(Clone)]
pub struct Assistant(Arc<Service>);
struct Service {
    queue: OnceLock<Result<Queue, String>>,
    computer: Computer,
    #[cfg(target_os = "linux")]
    paint: crate::paint::Paint,
    speech: Speech,
    busy: Busy,
    locked: AtomicBool,
    stops: AtomicU64,
    stop_voice: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

fn data() -> Result<PathBuf, String> {
    Ok(dirs::data_dir()
        .ok_or("No data directory")?
        .join("delulu-talks"))
}
pub fn settings() -> Settings {
    dirs::config_dir()
        .and_then(|d| std::fs::read(d.join("delulu-talks/settings.json")).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

struct Host(PathBuf);
impl EngineHost for Host {
    fn models_dir(&self) -> PathBuf {
        self.0.clone()
    }
    fn before_load(&self) {}
    fn loaded(&self, _: String, _: Result<String, String>) {}
}

/// Use the resident speech worker where available. A standalone task daemon
/// without dictation starts a local engine only when audio is submitted.
pub fn speech(sender: Option<mpsc::Sender<EngineJob>>) -> Speech {
    let engine = OnceLock::new();
    if let Some(tx) = sender {
        let _ = engine.set(tx);
    }
    Arc::new(move |samples| {
        let config = settings();
        if engine.get().is_none() {
            let models = data()?.join("models");
            let id = stt::ready_model(&models, &config.model)
                .ok_or("Install a speech model in Models first.")?;
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("assistant-stt".into())
                .spawn(move || stt::engine_thread(Host(models), rx))
                .map_err(|e| e.to_string())?;
            tx.send(EngineJob::Load(id)).map_err(|e| e.to_string())?;
            let _ = engine.set(tx);
        }
        let (reply, mut rx) = tokio::sync::oneshot::channel();
        engine
            .get()
            .ok_or("Speech engine unavailable")?
            .send(EngineJob::Transcribe(
                samples,
                delulu_stt::Language::from_setting(&config.language, &config.allowed_languages),
                None,
                reply,
            ))
            .map_err(|e| e.to_string())?;
        let deadline = std::time::Instant::now() + Duration::from_secs(200);
        loop {
            match rx.try_recv() {
                Ok(result) => return result.map(|r| r.text),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(25))
                }
                _ => return Err("The speech worker did not answer.".into()),
            }
        }
    })
}

impl Assistant {
    pub fn new(speech: Speech, busy: Busy) -> Self {
        Self(Arc::new(Service {
            queue: OnceLock::new(),
            computer: Computer::new(),
            #[cfg(target_os = "linux")]
            paint: Default::default(),
            speech,
            busy,
            locked: AtomicBool::new(false),
            stops: AtomicU64::new(0),
            stop_voice: OnceLock::new(),
        }))
    }
    pub fn with_stop(self, stop: impl Fn() + Send + Sync + 'static) -> Self {
        let _ = self.0.stop_voice.set(Box::new(stop));
        self
    }
    pub fn drawing(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        return self.0.paint.frame();
        #[cfg(not(target_os = "linux"))]
        None
    }
    pub fn stop_drawing(&self) {
        #[cfg(target_os = "linux")]
        self.0.paint.stop();
    }
    pub fn call(&self, request: Value) -> Result<Value, String> {
        let before = self.0.stops.load(Ordering::Acquire);
        let op = request
            .get("op")
            .and_then(Value::as_str)
            .ok_or("Specify an Assistant operation.")?;
        if self.0.locked.load(Ordering::Acquire) && !matches!(op, "stop_all" | "cancel") {
            return Err("Unlock the session before delegating work.".into());
        }
        match op {
            "dive_guard" => {
                return Ok(json!({"stopGeneration":self.0.stops.load(Ordering::Acquire)}))
            }
            #[cfg(target_os = "linux")]
            "kleki" => {
                return self.0.paint.draw(&request, || {
                    self.0.locked.load(Ordering::Acquire)
                        || self.0.stops.load(Ordering::Acquire) != before
                })
            }
            "drawing" => return Ok(json!(self.drawing())),
            "stop_drawing" => {
                self.stop_drawing();
                return Ok(json!({}));
            }
            "computer" => {
                let generation = self.0.stops.load(Ordering::Acquire);
                if request
                    .get("stopGeneration")
                    .is_some_and(|g| g.as_u64() != Some(generation))
                {
                    return Ok(
                        json!({"stopGeneration":generation,"connected":false,"windows":[],"reason":"Observation stopped."}),
                    );
                }
                let mut snapshot = value(self.0.computer.snapshot())?;
                if generation != self.0.stops.load(Ordering::Acquire) {
                    self.0.computer.stop();
                    return Ok(
                        json!({"stopGeneration":self.0.stops.load(Ordering::Acquire),"connected":false,"windows":[],"reason":"Observation stopped."}),
                    );
                }
                snapshot["stopGeneration"] = json!(generation);
                return Ok(snapshot);
            }
            "gesture" => {
                let token = request["token"].as_str().ok_or("Select a window first.")?;
                let gesture = serde_json::from_value(request["gesture"].clone())
                    .map_err(|e| e.to_string())?;
                self.0.computer.gesture(token, gesture)?;
                return Ok(json!({}));
            }
            "capture" => {
                return value(
                    self.0
                        .computer
                        .capture(request["token"].as_str().ok_or("Select a window first.")?)?,
                )
            }
            "stop_all" => self.stop_observation(),
            _ => {}
        }
        self.0
            .queue
            .get_or_init(|| {
                Queue::open(
                    data()?.join("assistant"),
                    self.0.speech.clone(),
                    self.0.busy.clone(),
                )
            })
            .as_ref()
            .map_err(Clone::clone)?
            .call(request)
    }

    fn stop_observation(&self) {
        if let Some(stop) = self.0.stop_voice.get() {
            stop()
        }
        self.0.stops.fetch_add(1, Ordering::AcqRel);
        self.stop_drawing();
        self.0.computer.stop()
    }

    /// No session changes. A reported lock invalidates previews and stops
    /// already-running work. A system without logind gets no GUI input.
    #[cfg(target_os = "linux")]
    pub async fn monitor_lock(self) {
        let Ok(bus) = zbus::Connection::system().await else {
            return;
        };
        // The "auto" alias can differ from the object path in change
        // notifications. Never rely on cached properties for lock detection.
        let Ok(proxy) = zbus::proxy::Builder::<zbus::Proxy>::new(&bus)
            .destination("org.freedesktop.login1")
            .expect("static destination")
            .path("/org/freedesktop/login1/session/auto")
            .expect("static path")
            .interface("org.freedesktop.login1.Session")
            .expect("static interface")
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
        else {
            return;
        };
        loop {
            let Ok(locked) = proxy.get_property::<bool>("LockedHint").await else {
                return;
            };
            if locked && !self.0.locked.swap(true, Ordering::AcqRel) {
                self.stop_observation();
                if let Some(Ok(queue)) = self.0.queue.get() {
                    let queue = queue.clone();
                    let _ =
                        tokio::task::spawn_blocking(move || queue.call(json!({"op":"stop_all"})))
                            .await;
                }
            } else if !locked {
                self.0.locked.store(false, Ordering::Release)
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

fn value(v: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}
