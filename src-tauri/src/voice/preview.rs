//! One short-lived engine per audition. It reads text from stdin, writes a WAV,
//! and has no player or resident children. The webview owns playback.
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);
const MAX_WAV: u64 = 8 * 1024 * 1024;
const STOPPED: &str = "Voice preview stopped.";

fn validate(text: &str, voice: &str, lang: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.contains('\0') || text.encode_utf16().count() > 400 {
        return Err("Enter between 1 and 400 characters to preview.".into());
    }
    if !delulu_models::SUPERTONIC_VOICES.contains(&voice) {
        return Err("Choose an available voice.".into());
    }
    if !matches!(lang, "en" | "nl") {
        return Err("Choose English or Dutch.".into());
    }
    Ok(())
}

struct Render {
    dir: PathBuf,
    child: Option<Child>,
}

impl Drop for Render {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Includes the engine's partial WAV on cancellation.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Render {
    fn start(mut command: Command, text: &str, id: u64) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("delulu-preview-{}-{id}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("Could not prepare voice preview: {e}"))?;
        let mut render = Self { dir, child: None };
        let log = File::create(render.dir.join("error")).map_err(|e| e.to_string())?;
        let child = command
            .arg("--out")
            .arg(render.dir.join("sample.wav"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .map_err(|e| format!("Could not start the voice engine: {e}"))?;
        let child = render.child.insert(child);
        child
            .stdin
            .take()
            .expect("piped")
            .write_all(text.as_bytes())
            .map_err(|e| format!("Could not send preview text: {e}"))?;
        Ok(render)
    }

    fn poll(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(status) = self
            .child
            .as_mut()
            .expect("running")
            .try_wait()
            .map_err(|e| format!("Could not check the voice engine: {e}"))?
        else {
            return Ok(None);
        };
        self.child = None;
        if !status.success() {
            let mut detail = String::new();
            if let Ok(file) = File::open(self.dir.join("error")) {
                let _ = file.take(1024).read_to_string(&mut detail);
            }
            return Err(format!(
                "Could not generate voice preview. {}",
                detail.trim()
            ));
        }
        let mut wav = Vec::new();
        File::open(self.dir.join("sample.wav"))
            .and_then(|f| f.take(MAX_WAV + 1).read_to_end(&mut wav))
            .map_err(|e| format!("Could not read voice preview: {e}"))?;
        if wav.len() as u64 > MAX_WAV {
            return Err("Preview too long. Try a shorter sample.".into());
        }
        if wav.len() <= 44 || !wav.starts_with(b"RIFF") || &wav[8..12] != b"WAVE" {
            return Err("The voice engine returned no playable audio.".into());
        }
        Ok(Some(wav))
    }
}

fn engine(voice: &str, lang: &str) -> Result<Command, String> {
    if super::INSTALLING.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("Wait for the voice model to finish installing.".into());
    }
    let models = dirs::data_dir()
        .ok_or("No data folder")?
        .join("delulu-talks/models");
    let model = &delulu_models::SUPERTONIC_3;
    if !model.installed(&models) {
        return Err("Install the voice model on the Models page.".into());
    }
    let path =
        delulu_cleanup::helper_path().ok_or("Voice engine missing. Reinstall Delulu Talks.")?;
    Ok(engine_command(
        path,
        models.join(model.path),
        super::settings_path()?,
        voice,
        lang,
    ))
}

fn engine_command(
    path: PathBuf,
    model_dir: PathBuf,
    settings: PathBuf,
    voice: &str,
    lang: &str,
) -> Command {
    let mut command = Command::new(path);
    command
        .args([
            "tts",
            "--once",
            "--voice",
            voice,
            "--lang",
            lang,
            "--model-dir",
        ])
        .arg(model_dir)
        .arg("--lexicon")
        .arg(settings.with_file_name("lexicon-nl.tsv"));
    if let Some(steps) = fs::read(settings)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|s| s["steps"].as_u64())
        .filter(|n| (1..=32).contains(n))
    {
        command.arg("--steps").arg(steps.to_string());
    }
    command
}

/// A stop can overtake a pending start on the blocking pool. Keep the highest
/// request id even after stopping so a late start cannot resurrect that job.
#[derive(Default)]
struct Slot {
    latest: u64,
    active: Option<Render>,
}

impl Slot {
    fn start(&mut self, id: u64, command: Command, text: &str) -> Result<(), String> {
        if id <= self.latest {
            return Err(STOPPED.into());
        }
        self.stop(id);
        self.active = Some(Render::start(command, text, id)?);
        Ok(())
    }

    fn stop(&mut self, id: u64) {
        if id >= self.latest {
            self.latest = id;
            self.active = None;
        }
    }

    fn poll(&mut self, id: u64, elapsed: Duration) -> Result<Option<Vec<u8>>, String> {
        if self.latest != id {
            return Err(STOPPED.into());
        }
        let render = self.active.as_mut().ok_or(STOPPED)?;
        let result = if elapsed >= LIMIT {
            Err("Voice preview timed out. Try a shorter sample.".into())
        } else {
            render.poll()
        };
        if !matches!(result, Ok(None)) {
            self.active = None;
        }
        result
    }
}

#[derive(Default, Clone)]
pub struct Previews(Arc<Mutex<Slot>>);

impl Previews {
    pub fn cancel(&self) {
        self.0.lock().unwrap().active = None;
    }

    pub fn shutdown(&self) {
        self.0.lock().unwrap().stop(u64::MAX);
    }
}

#[tauri::command]
pub fn stop_voice_preview(previews: tauri::State<'_, Previews>, id: u64) {
    previews.0.lock().unwrap().stop(id);
}

#[tauri::command]
pub async fn preview_voice(
    previews: tauri::State<'_, Previews>,
    id: u64,
    text: String,
    voice: String,
    lang: String,
) -> Result<tauri::ipc::Response, String> {
    validate(&text, &voice, &lang)?;
    let slot = previews.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let command = engine(&voice, &lang)?;
        let started = Instant::now();
        slot.lock().unwrap().start(id, command, &text)?;
        loop {
            let audio = slot.lock().unwrap().poll(id, started.elapsed())?;
            if let Some(wav) = audio {
                return Ok(tauri::ipc::Response::new(wav));
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_short_samples_and_known_voice_and_language_are_accepted() {
        assert!(validate(&"😄".repeat(200), "F5", "en").is_ok());
        assert!(validate("Hallo!", "M1", "nl").is_ok());
        for text in ["  \n", "a\0b", &"x".repeat(401), &"😄".repeat(201)] {
            assert!(validate(text, "F1", "nl").is_err());
        }
        assert!(validate("Hello", "--output", "nl").is_err());
        assert!(validate("Hello", "M2", "auto").is_err());
    }

    fn fake(dir: &tempfile::TempDir, body: &str) -> Command {
        let path = dir.path().join("fake engine");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Command::new(path)
    }

    fn finish(slot: &mut Slot, id: u64) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        loop {
            if let Some(wav) = slot.poll(id, start.elapsed())? {
                return Ok(wav);
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn arbitrary_text_goes_to_stdin_and_the_private_file_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let cmd = fake(
            &tmp,
            r#"
            [ "$1 $2 $3 $4 $5 $6" = "tts --once --voice F3 --lang nl" ] || exit 1
            shift 6
            [ "$1 $2 $3" = "--model-dir voice model --lexicon" ] || exit 2
            [ "${4##*/}" = "lexicon-nl.tsv" ] || exit 3
            shift 4
            [ "$#" = 4 ] && [ "$1 $2 $3" = "--steps 6 --out" ] || exit 4
            shift 2
            printf 'RIFF0000WAVE%032d' 0 > "$2"
            cat >> "$2"
        "#,
        );
        let settings = tmp.path().join("settings.json");
        fs::write(&settings, r#"{"steps":6}"#).unwrap();
        let cmd = engine_command(
            cmd.get_program().into(),
            "voice model".into(),
            settings,
            "F3",
            "nl",
        );
        let mut slot = Slot::default();
        let text = "--out $(echo hi) 'hello'\n$HOME";
        slot.start(10, cmd, text).unwrap();
        let dir = slot.active.as_ref().unwrap().dir.clone();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o077, 0);
        let bytes = finish(&mut slot, 10).unwrap();
        assert_eq!(&bytes[44..], text.as_bytes());
        assert!(!dir.exists());
    }

    #[test]
    fn errors_and_invalid_audio_do_not_leave_a_job_or_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut slot = Slot::default();
        for (id, body, expected) in [
            (
                20,
                "cat >/dev/null; echo 'model failed' >&2; exit 1",
                "model failed",
            ),
            (21, "cat > \"$2\"", "no playable audio"),
            (
                22,
                "cat >/dev/null; dd if=/dev/zero of=\"$2\" bs=1024 count=8193",
                "too long",
            ),
        ] {
            slot.start(id, fake(&tmp, body), "hello").unwrap();
            let dir = slot.active.as_ref().unwrap().dir.clone();
            assert!(finish(&mut slot, id).unwrap_err().contains(expected));
            assert!(slot.active.is_none());
            assert!(!dir.exists());
        }
    }

    #[test]
    fn late_requests_stop_timeout_and_exit_never_leave_the_engine_running() {
        let tmp = tempfile::tempdir().unwrap();
        let cmd = fake(&tmp, "exec sleep 30");
        let engine = || Command::new(cmd.get_program());
        let previews = Previews::default();
        let mut slot = previews.0.lock().unwrap();
        slot.stop(30);
        assert!(slot.start(30, engine(), "late").is_err());
        slot.start(31, engine(), "first").unwrap();
        let first = slot.active.as_ref().unwrap().dir.clone();
        slot.start(32, engine(), "next").unwrap();
        assert!(!first.exists());
        slot.stop(31);
        assert!(slot.poll(31, Duration::ZERO).is_err());
        assert!(slot.poll(32, Duration::ZERO).unwrap().is_none());
        let second = slot.active.as_ref().unwrap().dir.clone();
        slot.stop(32);
        assert!(!second.exists());
        slot.start(33, engine(), "timeout").unwrap();
        assert!(slot.poll(33, LIMIT).unwrap_err().contains("timed out"));
        assert!(slot.active.is_none());
        slot.start(34, engine(), "hide").unwrap();
        drop(slot);
        previews.cancel();
        let mut slot = previews.0.lock().unwrap();
        assert!(slot.active.is_none());
        slot.start(35, engine(), "quit").unwrap();
        let dir = slot.active.as_ref().unwrap().dir.clone();
        let pid = slot.active.as_ref().unwrap().child.as_ref().unwrap().id();
        drop(slot);
        previews.shutdown();
        assert!(!dir.exists());
        assert!(!Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success());
        assert!(previews
            .0
            .lock()
            .unwrap()
            .start(36, engine(), "pending")
            .is_err());
    }
}
