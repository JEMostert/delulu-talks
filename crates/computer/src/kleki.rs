//! One disposable Chromium target per picture. CDP is on inherited pipes only.
//! No shared profile, listening port, compositor seat or arbitrary JS/URL API.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
type Point = [f64; 2];
const URL: &str = "https://kleki.com/";
const WIDTH: u32 = 880;
const HEIGHT: u32 = 768;

fn executable() -> Result<PathBuf> {
    for path in [
        "/usr/bin/chromium",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
    ] {
        if std::path::Path::new(path).is_file() {
            return Ok(path.into());
        }
    }
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    cache
        .and_then(|root| std::fs::read_dir(root.join("ms-playwright")).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let version = entry
                .file_name()
                .to_str()?
                .strip_prefix("chromium-")?
                .parse::<u32>()
                .ok()?;
            let path = entry.path().join("chrome-linux64/chrome");
            path.is_file().then_some((version, path))
        })
        .max()
        .map(|(_, p)| p)
        .ok_or("Install Chromium to draw in Kleki.".into())
}
struct Page {
    child: Child,
    _profile: tempfile::TempDir,
    tx: UnixStream,
    rx: BufReader<UnixStream>,
    session: Option<String>,
    id: u64,
    deadline: Instant,
}
impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Page {
    fn open() -> Result<Self> {
        let mut cmd = Command::new(executable()?);
        let profile = tempfile::tempdir().map_err(|e| e.to_string())?;
        let (tx, input) = UnixStream::pair().map_err(|e| e.to_string())?;
        let (rx, output) = UnixStream::pair().map_err(|e| e.to_string())?;
        let timeout = Some(Duration::from_secs(8));
        rx.set_read_timeout(timeout).map_err(|e| e.to_string())?;
        tx.set_write_timeout(timeout).map_err(|e| e.to_string())?;
        cmd.args([
            "--headless=new",
            // This temporary profile has no logins. Don't prompt for a keyring.
            "--password-store=basic",
            "--remote-debugging-pipe",
            "--disable-background-networking",
            "--disable-extensions",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-dev-shm-usage",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg("about:blank")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        let (a, b) = (input.as_raw_fd(), output.as_raw_fd());
        // SAFETY: descriptors live through spawn. Only async-signal-safe syscalls
        // in the child. Duplicate above 4 first to avoid source/destination aliasing.
        unsafe {
            cmd.pre_exec(move || {
                let i = libc::fcntl(a, libc::F_DUPFD_CLOEXEC, 5);
                let o = libc::fcntl(b, libc::F_DUPFD_CLOEXEC, 5);
                if i < 0 || o < 0 || libc::dup2(i, 3) < 0 || libc::dup2(o, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut p = Self {
            child: cmd.spawn().map_err(|e| e.to_string())?,
            _profile: profile,
            tx,
            rx: BufReader::new(rx),
            session: None,
            id: 0,
            deadline: Instant::now() + Duration::from_secs(75),
        };
        drop((input, output));
        let target = p.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let attached = p.call(
            "Target.attachToTarget",
            json!({"targetId":target["targetId"],"flatten":true}),
        )?;
        p.session = Some(
            attached["sessionId"]
                .as_str()
                .ok_or("No browser session.")?
                .into(),
        );
        p.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1152,"height":768,"deviceScaleFactor":1,"mobile":false}),
        )?;
        let nav = p.call("Page.navigate", json!({"url":URL}))?;
        if nav["errorText"].is_string() {
            return Err(format!("Kleki failed to load: {}", nav["errorText"]));
        }
        Ok(p)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let mut msg = json!({"id":self.id,"method":method,"params":params});
        if let Some(session) = &self.session {
            msg["sessionId"] = json!(session);
        }
        let mut data = msg.to_string().into_bytes();
        data.push(0);
        self.tx.write_all(&data).map_err(|e| e.to_string())?;
        loop {
            if Instant::now() > self.deadline {
                return Err("Drawing timed out.".into());
            }
            data.clear();
            (&mut self.rx)
                .take(6_000_000)
                .read_until(0, &mut data)
                .map_err(|e| format!("Kleki browser stopped responding during {method}: {e}"))?;
            if data.pop() != Some(0) {
                return Err("Lost the drawing browser.".into());
            }
            let mut r: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
            if r["id"] == self.id {
                if !r["result"].is_object() {
                    return Err(format!("Browser rejected {method}."));
                }
                return Ok(r["result"].take());
            }
        }
    }
    fn js(&mut self, expression: &str) -> Result<Value> {
        let mut r = self.call(
            "Runtime.evaluate",
            json!({"expression":expression,"returnByValue":true}),
        )?;
        if !r["exceptionDetails"].is_null() {
            return Err("Kleki page changed.".into());
        }
        Ok(r["result"]["value"].take())
    }
    fn capture(&mut self, scale: f64) -> Result<String> {
        self.call("Page.captureScreenshot",json!({"format":"png","clip":{"x":0,"y":0,"width":WIDTH,"height":HEIGHT,"scale":scale}}))?["data"]
            .as_str().map(str::to_owned).ok_or("No canvas image.".into())
    }
    fn mouse(&mut self, kind: &str, [x, y]: Point, down: bool) -> Result<()> {
        self.call("Input.dispatchMouseEvent",json!({"type":kind,"x":x,"y":y,"buttons":if down{1}else{0},
        "button":if down||kind=="mouseReleased"{"left"}else{"none"},"clickCount":if kind=="mouseMoved"{0}else{1}}))?;
        Ok(())
    }
    fn preview(&mut self, [x, y]: Point, down: bool) -> Result<String> {
        let sx = if x > 808.0 { -1 } else { 1 };
        let sy = if y > 692.0 { -1 } else { 1 };
        let size = if down { 0.85 } else { 1.0 };
        if self.js(&format!("(()=>{{const c=document.getElementById('dive-oyster');if(!c||location.href!=='{URL}')return false;c.style.transform='translate({x}px,{y}px) scale({sx},{sy}) scale({size})';return true}})()"))?!=true{return Err("Lost Kleki cursor.".into())}
        self.capture(0.5)
    }
}
fn validate(paths: &[Vec<Point>]) -> Result<()> {
    if paths.is_empty()
        || paths.len() > 128
        || paths.iter().map(Vec::len).sum::<usize>() > 2400
        || paths.iter().any(|p| {
            p.is_empty()
                || p.iter()
                    .any(|[x, y]| !(1.0..879.0).contains(x) || !(1.0..767.0).contains(y))
        })
    {
        return Err("Use 1–128 strokes, up to 2400 points total, x 1–878 and y 1–766.".into());
    }
    Ok(())
}
/// A single point clicks. Longer polylines hold the button across every vertex.
pub fn draw(
    paths: Vec<Vec<Point>>,
    cancel: impl Fn() -> bool,
    mut publish: impl FnMut(String),
) -> Result<Vec<u8>> {
    validate(&paths)?;
    let check = || {
        if cancel() {
            Err("Drawing stopped.")
        } else {
            Ok(())
        }
    };
    check()?;
    let mut page = Page::open()?;
    let ready="location.href==='https://kleki.com/' && document.readyState==='complete' && [[1,1],[440,384],[878,766]].every(([x,y])=>document.elementFromPoint(x,y)?.tagName==='CANVAS')";
    let start = Instant::now();
    loop {
        check()?;
        if page.js(ready).unwrap_or_default() == true {
            break;
        }
        if start.elapsed() > Duration::from_secs(18) {
            return Err("Kleki did not expose a clear drawing canvas.".into());
        }
        sleep(Duration::from_millis(150));
    }
    sleep(Duration::from_millis(450));
    // A nonzero stabilizer trails the pointer and leaves closed paths open.
    check()?;
    if page.js(r#"(() => {
        const button = document.querySelector('button[name="stabilizer-strength"]');
        if (!button) return false;
        if (button.firstElementChild.textContent !== '0') {
            button.click();
            const off = [...document.querySelectorAll('[role=option]')].find(o => o.textContent === '0');
            if (!off) return false;
            off.click();
        }
        return button.firstElementChild.textContent === '0';
    })()"#)? != true {
        return Err("Could not disable Kleki stroke smoothing.".into());
    }
    page.mouse("mouseMoved", [980., 100.], false)?;
    sleep(Duration::from_millis(200));
    let before = page.capture(1.)?;
    let svg = STANDARD.encode(include_bytes!("oyster.svg"));
    page.js(&format!("(()=>{{const c=document.createElement('img');c.src='data:image/svg+xml;base64,{svg}';c.id='dive-oyster';c.style='position:fixed;left:0;top:0;pointer-events:none;z-index:2147483647;transform-origin:0 0;filter:drop-shadow(1px 3px 3px #10234455)';document.body.append(c)}})()"))?;
    let mut ticks = 0;
    for path in paths {
        check()?;
        if page.js(ready)? != true {
            return Err("Kleki canvas obstructed.".into());
        }
        let mut last = path[0];
        page.mouse("mouseMoved", last, false)?;
        publish(page.preview(last, false)?);
        check()?;
        page.mouse("mousePressed", last, true)?;
        let mut frame = Instant::now();
        for next in path.into_iter().skip(1) {
            let count = ((next[0] - last[0]).hypot(next[1] - last[1]) / 9.)
                .ceil()
                .max(1.) as usize;
            ticks += count;
            if ticks > 5000 {
                return Err("Drawing path too long.".into());
            }
            for i in 1..=count {
                check()?;
                let pt = std::array::from_fn(|j| {
                    last[j] + (next[j] - last[j]) * i as f64 / count as f64
                });
                page.mouse("mouseMoved", pt, true)?;
                if frame.elapsed() >= Duration::from_millis(65) {
                    publish(page.preview(pt, true)?);
                    frame = Instant::now();
                }
                sleep(Duration::from_millis(7));
            }
            last = next;
        }
        check()?;
        sleep(Duration::from_millis(20));
        check()?;
        page.mouse("mouseReleased", last, false)?;
        publish(page.preview(last, false)?);
    }
    check()?;
    page.js("document.getElementById('dive-oyster').remove()")?;
    page.mouse("mouseMoved", [980., 100.], false)?;
    sleep(Duration::from_millis(350));
    if page.js(ready)? != true {
        return Err("Kleki target changed.".into());
    }
    let after = page.capture(1.)?;
    if before == after {
        return Err("No visible change in Kleki.".into());
    }
    check()?;
    publish(page.capture(0.5)?);
    STANDARD.decode(after).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_canvas() {
        assert!(validate(&[]).is_err());
        assert!(validate(&[vec![[880., 10.]]]).is_err());
        assert!(validate(&[vec![[10., f64::NAN]]]).is_err());
        assert!(validate(&[vec![[1., 1.]; 2401]]).is_err());
        assert!(draw(vec![vec![[1., 1.]]], || true, |_| panic!()).is_err());
    }
    #[test]
    #[ignore = "requires Chromium and network access to Kleki"]
    fn real_drag() {
        let mut frames = Vec::new();
        let data = draw(
            vec![vec![[120., 150.], [720., 150.], [420., 650.], [120., 150.]]],
            || false,
            |f| frames.push(f),
        )
        .unwrap();
        assert!(frames.len() > 5);
        let mut r = png::Decoder::new(std::io::Cursor::new(data))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut pixels).unwrap();
        let at =
            |x: usize, y: usize| pixels[(y * info.width as usize + x) * info.color_type.samples()];
        assert!(at(400, 150) < 100 && at(400, 350) > 240 && at(570, 400) < 100);
    }
}
