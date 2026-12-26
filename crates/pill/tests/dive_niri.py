"""Opt-in native test. Run after cargo build -p delulu-pill on Linux with
Niri, Xvfb, dbus-run-session and the system Python GTK 3 bindings.

Only a private X display, Wayland compositor and bus see the test windows.
Use --app DIR to additionally exercise the installed-style app and CLI in DIR.
Add --kleki after --app DIR to draw on the live Kleki website with a fresh
Chromium profile. No microphone or playback is involved.
"""
import json
import os
from pathlib import Path
import select
import subprocess as sp
import sys
import tempfile
import time


def run():
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    bins = Path(sys.argv[2]) if sys.argv[1:2] == ["--app"] else target / "debug"
    binary = (bins / "delulu-pill").resolve(strict=True)
    extra = ["--app"] if sys.argv[1:2] == ["--app"] else []
    with tempfile.TemporaryDirectory(prefix="delulu-dive-", dir="/tmp") as home:
        env = dict(PATH="/usr/bin:/bin", HOME=home, XDG_RUNTIME_DIR=home,
                   LANG="C.UTF-8", LIBGL_ALWAYS_SOFTWARE="1", NO_AT_BRIDGE="1",
                   GIO_USE_VFS="local")
        if "--kleki" in sys.argv and extra:
            extra.append("--kleki")
            installed = Path.home() / ".cache/ms-playwright"
            if installed.is_dir():
                cache = Path(home) / "cache"
                cache.mkdir()
                (cache / "ms-playwright").symlink_to(installed)
        sp.run(["xvfb-run", "-a", "dbus-run-session", "--", "/usr/bin/python3",
                __file__, "--isolated", binary, *extra], env=env, check=True, timeout=150 if "--kleki" in extra else 60)


def isolated(binary, scenario=None):
    home = Path(os.environ["HOME"])
    if (home != Path(os.environ["XDG_RUNTIME_DIR"]) or home.parent != Path("/tmp")
            or not home.name.startswith("delulu-dive-") or not os.environ.get("DISPLAY")
            or any(k in os.environ for k in ("WAYLAND_DISPLAY", "NIRI_SOCKET", "WAYLAND_SOCKET"))):
        raise SystemExit("Expected a fresh Xvfb session")
    config = home / "config.kdl"
    config.write_text("hotkey-overlay { skip-at-startup; }\nanimations { off; }\n"
                      "xwayland-satellite { off; }\n")
    with sp.Popen(["niri", "-c", config]) as niri:
        try:
            for _ in range(150):
                sockets = list(home.glob(f"niri.wayland-*.{niri.pid}.sock"))
                if sockets and sockets[0].is_socket():
                    break
                if niri.poll() is not None:
                    raise RuntimeError("Nested niri exited")
                time.sleep(.02)
            else:
                raise RuntimeError("Nested niri has no IPC socket")
            os.environ.update(WAYLAND_DISPLAY=sockets[0].name.split(".")[1],
                              GDK_BACKEND="wayland", NIRI_SOCKET=str(sockets[0]),
                              XDG_CURRENT_DESKTOP="niri")
            del os.environ["DISPLAY"]
            (scenario or test)(home, binary)
        finally:
            niri.terminate()


def test(home, binary):
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk

    def msg(query):
        return json.loads(sp.check_output(["niri", "msg", "-j", query]))

    def pump(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            time.sleep(.005)

    window, entry = Gtk.Window(), Gtk.Entry()
    window.add(entry)
    window.show_all()
    entry.grab_focus()
    pump(.4)
    target = msg("focused-window")
    assert target["pid"] == os.getpid()

    def check(visible):
        layers = [l for l in msg("layers") if l["namespace"] == "delulu-dive"]
        assert len(layers) == int(visible)
        if visible:
            assert layers[0]["keyboard_interactivity"] == "None"
            assert layers[0]["layer"] == "Overlay"
        assert msg("focused-window")["id"] == target["id"] and entry.is_focus()

    for flags in ([], ["--reduce-motion"]):
        env = dict(os.environ, DELULU_PILL_TRACE="1", WAYLAND_DEBUG="client")
        log = home / "trace"
        with log.open("w") as trace, sp.Popen(
            [binary, "--dive", *flags], stdin=sp.PIPE, stdout=sp.PIPE,
            stderr=trace, text=True, env=env
        ) as pill:
            def send(state, level=0, label="", delay=.16):
                print(json.dumps(dict(state=state, level=level, label=label)),
                      file=pill.stdin, flush=True)
                pump(delay)

            try:
                check(False)
                send("idle")
                assert select.select([pill.stdout], [], [], 2)[0]
                assert pill.stdout.readline().strip() == "dive-ready"
                check(True)
                for x in (0., .2, .4, .75, .9, 1., .8, .4, .2, 0.) * 2:
                    send("listening", x, delay=.033)
                check(True)
                send("thinking")
                send("speaking", .75, "A short reply")
                check(True)
                for state in ("attention", "done"):
                    send("hidden")
                    check(False)
                    send(state)
                    check(True)
            finally:
                pill.stdin.close()
                try:
                    assert pill.wait(timeout=2) == 0
                except sp.TimeoutExpired:
                    pill.kill()
                    raise
            assert not pill.stdout.read()
        check(False)
        trace = log.read_text()
        assert "A short reply" not in trace
        assert ".add(" not in trace  # all created input regions stay empty
        for request in ("set_anchor(1)", "set_keyboard_interactivity(0)",
                        "set_exclusive_zone(0)", "create_region", "set_input_region"):
            assert trace.count(request) == 3, request
        print("Dive focus, input regions, readiness, speech levels, hide/show, EOF OK", flags)


    if "--app" not in sys.argv:
        return
    bins = Path(binary).parent
    app = bins / "delulu-talks"
    daemon = bins / "delulud"
    env = dict(os.environ, XDG_CONFIG_HOME=str(home / "config"),
               XDG_CACHE_HOME=str(home / "cache"), XDG_DATA_HOME=str(home / "data"),
               DELULU_NO_PORTALS="1", WEBKIT_DISABLE_DMABUF_RENDERER="1",
               DELULU_PILL=binary)

    # Navigation changes focus only when explicitly requested. The synthetic
    # windows share a GTK client and never receive synthetic keys or clicks.
    other = Gtk.Window()
    other.set_title("Dive Navigation Fixture")
    other.show_all()
    pump(.35)
    second = msg("focused-window")
    assert second["id"] != target["id"]

    def desktop(*args):
        data = sp.check_output([daemon, "desktop", *args], env=env, timeout=6)
        pump(.15)
        return json.loads(data)["switched"]["id"]

    assert desktop("focus", str(target["id"])) == target["id"]
    assert desktop("go", "Dive Navigation Fixture") == second["id"]
    assert msg("focused-window")["id"] == second["id"]
    other.destroy()
    pump(.35)
    check(False)
    print("Explicit navigation by Niri ID and window title OK")

    def await_layer(visible):
        for _ in range(160):
            pump(.05)
            assert process.poll() is None
            if any(row["namespace"] == "delulu-dive" for row in msg("layers")) == visible:
                check(visible)
                return
        raise AssertionError(f"Dive layer visibility never reached {visible}")

    # Start hidden, check the queue, end via single-instance IPC, repeat, then
    # exercise the global emergency stop from an independent CLI connection.
    with sp.Popen([app, "--dive-check"], env=env) as process:
        try:
            await_layer(True)
            for arg, expected in (("--end-dive", False), ("--dive-check", True)):
                sp.run([app, arg], env=env, check=True, timeout=6)
                await_layer(expected)
            def call(op):
                return json.loads(sp.check_output([daemon, "tasks", "@stdin"],
                    input=json.dumps({"op": op}).encode(), env=env, timeout=6))
            if "--kleki" in sys.argv:
                paint = json.dumps({"op": "kleki", "strokes": [
                    [[150, 100], [730, 100], [440, 640], [150, 100]],
                    [[320, 225], [560, 225], [440, 440], [320, 225]],
                ]})
                for cancel in (True, False):
                    with sp.Popen([daemon, "tasks", paint], env=env, text=True,
                                  stdout=sp.PIPE, stderr=sp.PIPE) as draw:
                        frames = set()
                        deadline = time.monotonic() + 40
                        while draw.poll() is None and time.monotonic() < deadline:
                            pump(.08)
                            check(True)
                            frame = call("drawing")
                            if frame:
                                frames.add(frame)
                            if cancel and len(frames) >= 3:
                                call("stop_all")
                                break
                        output, error = draw.communicate(timeout=10)
                        assert len(frames) >= 3, error
                        if cancel:
                            assert draw.returncode and "stopped" in error
                            assert not list(home.rglob("Kleki-*.png"))
                            await_layer(False)
                            sp.run([app, "--dive-check"], env=env, check=True, timeout=6)
                            await_layer(True)
                        else:
                            assert draw.returncode == 0, error
                            image = Path(json.loads(output)["path"])
                            assert image.is_relative_to(home)
                            assert image.read_bytes().startswith(b"\x89PNG")
                print("Verified real Kleki drawing, live frames, unchanged GTK focus and mid-drag Stop all")
            before = call("dive_guard")
            assert not call("stop_all")["tasks"]
            await_layer(False)
            assert call("dive_guard")["stopGeneration"] > before["stopGeneration"]
            print("Hidden app, task check, second launch, end and CLI Stop all OK")
        finally:
            process.terminate()


if __name__ == "__main__":
    if sys.argv[1:2] == ["--isolated"]:
        isolated(sys.argv[2])
    else:
        run()
