//! Shared by the native pearl and the local CLI. Never hold a lock over CDP.
use serde_json::{json, Value};
use std::{
    io::Write,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Paint(Mutex<State>);
#[derive(Default)]
struct State {
    generation: u64,
    busy: bool,
    frame: Option<(Instant, String)>,
}
impl Paint {
    pub fn stop(&self) {
        let mut s = self.0.lock().unwrap();
        s.generation += 1;
        s.frame = None;
    }
    pub fn frame(&self) -> Option<String> {
        let mut s = self.0.lock().unwrap();
        if s.frame
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(5))
        {
            s.frame = None;
        }
        s.frame.as_ref().map(|(_, f)| f.clone())
    }
    pub fn draw(&self, request: &Value, stopped: impl Fn() -> bool) -> Result<Value, String> {
        let paths = serde_json::from_value(request["strokes"].clone())
            .map_err(|e| format!("Expected strokes of [x,y] pairs: {e}"))?;
        let generation = {
            let mut s = self.0.lock().unwrap();
            if s.busy {
                return Err("Another drawing is in progress.".into());
            }
            s.busy = true;
            s.frame = None;
            s.generation
        };
        let result = delulu_computer::kleki::draw(
            paths,
            || stopped() || self.0.lock().unwrap().generation != generation,
            |frame| {
                let mut s = self.0.lock().unwrap();
                if s.generation == generation {
                    s.frame = Some((Instant::now(), frame))
                }
            },
        );
        let mut s = self.0.lock().unwrap();
        s.busy = false;
        if stopped() || s.generation != generation {
            return Err("Drawing stopped.".into());
        }
        let image = result?;
        let directory = dirs::picture_dir()
            .or_else(|| dirs::home_dir().map(|p| p.join("Pictures")))
            .ok_or("Missing Pictures directory.")?
            .join("Delulu");
        let save = || -> std::io::Result<_> {
            std::fs::create_dir_all(&directory)?;
            let mut file = tempfile::Builder::new()
                .prefix("Kleki-")
                .suffix(".png")
                .tempfile_in(&directory)?;
            file.write_all(&image)?;
            Ok(file.keep()?.1)
        };
        let path = save().map_err(|e| format!("Could not save drawing: {e}"))?;
        Ok(
            json!({"path":path,"browser":"Chromium","site":"https://kleki.com/","canvasChanged":true}),
        )
    }
}
