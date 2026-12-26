//! Dive's visible pointer, shared by the app and the local CLI. Pictures go to
//! private files, because the agents that ask for them open files.
use base64::{engine::general_purpose::STANDARD, Engine};
use delulu_computer::pointer::Desk;
use serde_json::{json, Value};
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

/// How long the pointer stays on screen while the agent thinks.
const REST: Duration = Duration::from_secs(45);
const KEEP: usize = 6;

#[derive(Default)]
pub(crate) struct Hand {
    desk: Arc<Desk>,
    stops: AtomicU64,
}

impl Hand {
    pub fn stop(&self) {
        self.stops.fetch_add(1, Ordering::AcqRel);
        // A step in progress sees the count and lets go by itself. Waiting for
        // it here could hold up the app's own thread.
        let desk = self.desk.clone();
        std::thread::spawn(move || desk.rest(None));
    }

    pub fn run(&self, request: &Value, stopped: &dyn Fn() -> bool) -> Result<Value, String> {
        // Marks stay for as long as they are useful to the user.
        let rest = request["seconds"]
            .as_f64()
            .filter(|_| request["act"]["do"] == "mark")
            .map_or(REST, |s| Duration::from_secs_f64(s.clamp(1., 60.)));
        let act = serde_json::from_value(request["act"].clone())
            .map_err(|e| format!("The pointer did not understand that: {e}"))?;
        let before = self.stops.load(Ordering::Acquire);
        let stop = || stopped() || self.stops.load(Ordering::Acquire) != before;
        let result = self.desk.run(act, &stop);
        let (desk, used) = (self.desk.clone(), self.desk.used());
        std::thread::spawn(move || {
            std::thread::sleep(rest);
            desk.rest(Some(used));
        });
        let mut result = result?;
        let png = STANDARD
            .decode(result["png"].as_str().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        let path = save(&png).map_err(|e| format!("Could not save the picture: {e}"))?;
        let object = result.as_object_mut().ok_or("No picture.")?;
        object.remove("png");
        object.insert("picture".into(), json!(path));
        Ok(result)
    }
}

/// Only the newest few pictures are kept, in memory-backed storage.
fn save(png: &[u8]) -> std::io::Result<PathBuf> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let dir = dirs::runtime_dir()
        .ok_or_else(|| std::io::Error::other("no private runtime directory"))?
        .join("delulu-talks/pointer");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("look-{now}-{n}.png"));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(png)?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("look-"))
        })
        .collect();
    old.sort();
    old.truncate(old.len().saturating_sub(KEEP));
    for file in old {
        let _ = std::fs::remove_file(file);
    }
    Ok(path)
}
