#![cfg(target_os = "linux")]
//! Stock Niri on a private Xvfb with no access to the user's display,
//! compositor config or session bus. Only synthetic content is captured.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use delulu_computer::{Computer, Gesture, Key, Protocol, Snapshot};

#[test]
#[ignore = "requires niri, Xvfb, xauth, dbus-run-session, zenity and wl-clipboard"]
fn isolated_niri() {
    if std::env::var_os("DELULU_NESTED_FIXTURE").is_some() {
        synthetic_preview();
        return;
    }
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let status = Command::new("xvfb-run")
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_RUNTIME_DIR", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("GDK_BACKEND", "wayland")
        .env("GSK_RENDERER", "cairo")
        .env("GTK_A11Y", "none")
        .env("GDK_DEBUG", "no-portals")
        .env("GIO_USE_VFS", "local")
        .args([
            "-a",
            "dbus-run-session",
            "--",
            "sh",
            "-ec",
            r#"
            echo 'xwayland-satellite { off; }' > "$HOME/config.kdl"
            niri -c "$HOME/config.kdl" &
            compositor=$!
            trap 'kill "$compositor" 2>/dev/null || true; wait "$compositor" || true' EXIT
            export WAYLAND_DISPLAY=wayland-1
            export NIRI_SOCKET="$HOME/niri.$WAYLAND_DISPLAY.$compositor.sock"
            for i in $(seq 1 100); do
                if test -S "$NIRI_SOCKET"; then break; fi
                sleep .05
            done
            test -S "$NIRI_SOCKET"
            export DELULU_NESTED_FIXTURE="$compositor"
            "$1" --ignored --exact isolated_niri --nocapture
        "#,
            "nested",
        ])
        .arg(std::env::current_exe().unwrap())
        .status()
        .unwrap();
    assert!(status.success());
}

fn until(computer: &Computer, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let start = Instant::now();
    loop {
        let view = computer.snapshot();
        assert!(!view.input);
        if ready(&view) {
            return view;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "No synthetic window: {}",
            view.reason
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn synthetic_preview() {
    let pid: u32 = std::env::var("DELULU_NESTED_FIXTURE")
        .unwrap()
        .parse()
        .unwrap();
    let home = std::env::var("HOME").unwrap();
    assert!(home.starts_with("/tmp/"));
    assert_eq!(std::env::var("XDG_RUNTIME_DIR").unwrap(), home);
    assert_eq!(std::env::var("WAYLAND_DISPLAY").unwrap(), "wayland-1");
    assert_eq!(
        std::env::var("NIRI_SOCKET").unwrap(),
        format!("{home}/niri.wayland-1.{pid}.sock")
    );
    let computer = Computer::new();
    let mut target = Command::new("zenity")
        .args([
            "--info",
            "--title=DeluluFixture",
            "--text=Synthetic preview",
        ])
        .spawn()
        .unwrap();
    let target_pid = Some(target.id() as i32);
    until(&computer, |s| {
        s.windows.iter().any(|w| w.pid == target_pid && w.focused)
    });
    let mut foreground = Command::new("zenity")
        .args(["--info", "--title=HumanFixture", "--text=Keep focus"])
        .spawn()
        .unwrap();
    let foreground_pid = Some(foreground.id() as i32);
    let view = until(&computer, |s| {
        s.windows
            .iter()
            .any(|w| w.pid == foreground_pid && w.focused)
    });
    let window = view
        .windows
        .iter()
        .find(|w| w.pid == target_pid && !w.focused)
        .unwrap();
    assert_eq!(window.protocol, Protocol::Wayland);
    assert!(view.capture, "No toplevel capture");
    assert!(Command::new("wl-copy")
        .arg("sentinel")
        .status()
        .unwrap()
        .success());
    let frame = computer.capture(&window.token).unwrap();
    assert_eq!(frame.token, window.token);
    let png = STANDARD.decode(frame.png).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    assert!(
        pixels.as_chunks::<3>().0.iter().any(|p| p != &pixels[0..3]),
        "Expected more than one color"
    );
    assert!(computer
        .gesture(&window.token, Gesture::Key { key: Key::Enter })
        .is_err());
    let clipboard = Command::new("wl-paste").arg("-n").output().unwrap();
    assert!(clipboard.status.success());
    assert_eq!(clipboard.stdout, b"sentinel");
    assert!(computer
        .snapshot()
        .windows
        .iter()
        .any(|w| w.pid == foreground_pid && w.focused));
    target.kill().unwrap();
    target.wait().unwrap();
    until(&computer, |s| s.windows.iter().all(|w| w.pid != target_pid));
    assert!(computer.capture(&window.token).is_err());
    let current = computer
        .snapshot()
        .windows
        .into_iter()
        .find(|w| w.pid == foreground_pid)
        .unwrap();
    computer.stop();
    assert!(computer.capture(&current.token).is_err());
    foreground.kill().unwrap();
    foreground.wait().unwrap();
}
