use super::*;
use std::io::{BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;

fn check(flag: &AtomicBool, start: Instant) -> Result<(), String> {
    if flag.load(Ordering::Acquire) {
        Err("Stopped".into())
    } else if start.elapsed() > Duration::from_secs(30 * 60) {
        Err("Timed out after 30 minutes. Review partial effects.".into())
    } else {
        Ok(())
    }
}

pub(super) fn execute(
    q: &Queue,
    t: &Task,
    inputs: &[String],
    flag: &AtomicBool,
) -> Result<(String, String), String> {
    let start = Instant::now();
    check(flag, start)?;
    let progress = |n, msg: &str| q.progress(&t.id, n, msg);
    let save = |text: &str| {
        let path = q.0.dir.join(format!("{}.md", t.id));
        progress(50, "Writing private file");
        let mut temp = tempfile::NamedTempFile::new_in(&q.0.dir).map_err(err)?;
        temp.write_all(text.as_bytes()).map_err(err)?;
        temp.as_file().sync_all().map_err(err)?;
        check(flag, start)?;
        temp.persist_noclobber(&path).map_err(err)?;
        if fs::read(&path).map_err(err)? != text.as_bytes() {
            return Err("Saved file did not match the draft.".into());
        }
        Ok((
            path.display().to_string(),
            "Saved and verified by reading the file back.".into(),
        ))
    };
    match &t.job {
        Job::Draft { text } => save(text),
        Job::Tests { path } => {
            progress(10, "Running cargo test --offline --locked");
            tests(path, flag, start)
        }
        Job::Transcribe { path } => {
            let mut reader = hound::WavReader::new(BufReader::new(regular(path)?)).map_err(err)?;
            let spec = reader.spec();
            if spec.channels != 1
                || spec.sample_rate != 16000
                || spec.bits_per_sample != 16
                || spec.sample_format != hound::SampleFormat::Int
            {
                return Err("Choose a 16 kHz mono PCM16 WAV.".into());
            }
            let total = reader.duration() as usize;
            if total == 0 || total > 16000 * 60 * 180 {
                return Err("Select up to three hours of audio.".into());
            }
            let mut result = String::new();
            let mut read = 0;
            let mut samples = reader.samples::<i16>();
            let mut carry = Vec::new();
            while read < total {
                check(flag, start)?;
                // Decode directly into the speech worker's buffer. Only copy
                // the short tail that belongs to the next chunk.
                let count = (total - read).min(16000 * 15);
                let mut clip = Vec::with_capacity(count);
                clip.append(&mut carry);
                for _ in clip.len()..count {
                    let sample = samples.next().ok_or("Incomplete WAV data.")?.map_err(err)?;
                    clip.push(f32::from(sample) / 32768.);
                }
                if read + count < total {
                    // Prefer a quiet 40 ms interval in the last three seconds.
                    // Carry the unconsumed tail forward without overlap or gaps.
                    let cut = quiet_cut(&clip);
                    carry.extend_from_slice(&clip[cut..]);
                    clip.truncate(cut);
                }
                let pct = (read * 98 / total + 1) as u8;
                while (q.0.busy)() {
                    check(flag, start)?;
                    progress(pct, "Waiting for dictation");
                    std::thread::sleep(Duration::from_millis(100));
                }
                progress(pct, "Transcribing locally");
                read += clip.len();
                let text = (q.0.speech)(clip)?;
                check(flag, start)?;
                if !text.trim().is_empty() {
                    if !result.is_empty() {
                        result.push(' ')
                    }
                    result.push_str(text.trim());
                }
                if result.len() > 256 * 1024 {
                    return Err(
                        "Transcript exceeds 256 KiB. Split this meeting into shorter files.".into(),
                    );
                }
            }
            if result.is_empty() {
                return Err("No speech detected.".into());
            }
            Ok((
                result,
                format!(
                    "Decoded all {} seconds of local audio.",
                    total.div_ceil(16000)
                ),
            ))
        }
        Job::Actions { text } => Ok(actions(text)),
        Job::Extract => Ok(actions(inputs.first().ok_or("Missing transcript")?)),
        Job::Report => {
            let [transcript, tests, items] = inputs else {
                return Err("Missing workflow inputs.".into());
            };
            save(&format!("# Meeting report\n\n## Possible action items\n\n{items}\n\n## Project tests\n\n{tests}\n\n## Transcript\n\n{transcript}\n"))
        }
        Job::Editor { .. } => Err("Independent input unavailable.".into()),
    }
}

fn quiet_cut(clip: &[f32]) -> usize {
    const WINDOW: usize = 640;
    let offset = clip.len() - 16000 * 3;
    let energy = |samples: &[f32]| samples.iter().map(|x| x * x).sum::<f32>();
    let index = clip[offset..]
        .chunks(WINDOW)
        .map(energy)
        .enumerate()
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map_or(0, |(i, _)| i);
    offset + index * WINDOW + WINDOW / 2
}

fn regular(path: &str) -> Result<File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(err)?;
    if !f.metadata().map_err(err)?.is_file() {
        return Err("Choose a regular file.".into());
    }
    Ok(f)
}

fn actions(text: &str) -> (String, String) {
    let mut lines = Vec::new();
    for sentence in text.split_inclusive(['.', '!', '?', '\n']) {
        let sentence = sentence.trim();
        let folded = format!(" {} ", sentence.to_lowercase().replace('’', "'"));
        if [
            "todo",
            "to-do",
            "action item",
            " will ",
            "'ll ",
            " need to ",
            " needs to ",
            " must ",
            " please ",
            " follow up ",
            " zal ",
            " zullen ",
            " moet ",
            " moeten ",
            " actiepunt",
        ]
        .iter()
        .any(|marker| folded.contains(marker))
        {
            lines.push(format!("- {sentence}"))
        }
    }
    let count = lines.len();
    let result = if count == 0 {
        "No explicit commitments detected. Check the original text.".into()
    } else {
        lines.join("\n")
    };
    (
        result,
        format!("{count} possible commitments matched by phrase. Review before acting."),
    )
}

fn tests(path: &str, flag: &AtomicBool, start: Instant) -> Result<(String, String), String> {
    if location(path, true)? != path {
        return Err("Project path changed. Review before running tests.".into());
    }
    // The test harness has its own main. Both shipped executables enter
    // supervisor() before startup, keeping project code out of the app.
    let mut cmd = if cfg!(test) {
        cargo()
    } else {
        let mut guard = Command::new(std::env::current_exe().map_err(err)?);
        guard.arg("--assistant-cargo-worker").stdin(Stdio::piped());
        guard
    };
    cmd.current_dir(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: establish a dedicated session before exec. The child has no
    // controlling terminal and no other application can join its group.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            libc::nice(10);
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Cannot start Cargo: {e}"))?;
    let group = -(child.id() as i32);
    // Keep this pipe open until the child exits. EOF means the daemon died.
    let mut lifetime = child.stdin.take();
    if let Some(pipe) = &mut lifetime {
        if let Err(e) = pipe.write_all(b"run\n") {
            let _ = child.wait();
            return Err(err(e));
        }
    }
    // Drain both streams concurrently, retaining only bounded diagnostics.
    fn tail(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            let mut bytes = Vec::new();
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() > 4096 {
                    bytes.drain(..bytes.len() - 4096);
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        rx
    }
    let stdout = tail(child.stdout.take().unwrap());
    let stderr = tail(child.stderr.take().unwrap());
    let status = loop {
        if let Err(e) = check(flag, start) {
            // SAFETY: our unreaped child leads a new process group.
            unsafe {
                libc::kill(group, libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(e);
        }
        if let Some(status) = child.try_wait().map_err(err)? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = stdout
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    let errors = stderr
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    if !status.success() {
        return Err(format!("Cargo exited with {status}.\n{out}\n{errors}"));
    }
    let summary = out
        .lines()
        .filter(|l| l.starts_with("test result:"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok((
        format!("cargo test --offline --locked in {path} exited with code 0.\n{summary}"),
        "Verified Cargo exit code 0.".into(),
    ))
}

fn cargo() -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(["test", "--offline", "--locked"])
        .env("CARGO_BUILD_JOBS", "2")
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null());
    cmd
}

/// The parent's private pipe carries no commands, arguments or project path.
/// EOF also kills any still-running Cargo descendants on a daemon crash.
pub fn supervisor() -> ! {
    let pid = std::process::id() as i32;
    let mut ready = [0; 4];
    if unsafe { libc::getsid(0) } != pid
        || std::io::stdin().read_exact(&mut ready).is_err()
        || &ready != b"run\n"
    {
        std::process::exit(2)
    }
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_exact(&mut [0]);
        // SAFETY: this process is the leader of the private session.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    });
    let code = match cargo().status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("Cannot start Cargo: {e}");
            1
        }
    };
    std::process::exit(code)
}
