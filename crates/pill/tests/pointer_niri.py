"""Opt-in native test of Dive's visible pointer. Run on Linux after
cargo build -p delulu-daemon with Niri, Xvfb, dbus-run-session, libXtst and the
system Python GTK 3 bindings. DELULU_BIN_DIR selects other binaries.

Everything happens in a private X display and Wayland compositor. The part of
the user's mouse is played through that X display.
"""
import ctypes
import json
import os
from pathlib import Path
import runpy
import subprocess as sp
import sys
import tempfile
import time


def run():
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    bins = Path(os.environ.get("DELULU_BIN_DIR", target / "debug")).resolve(strict=True)
    # Pass a scale to test a monitor that is not at 100%.
    scale = float(sys.argv[1]) if len(sys.argv) > 1 else 1
    with tempfile.TemporaryDirectory(prefix="delulu-dive-", dir="/tmp") as home:
        env = dict(PATH="/usr/bin:/bin", HOME=home, XDG_RUNTIME_DIR=home,
                   LANG="C.UTF-8", LIBGL_ALWAYS_SOFTWARE="1", NO_AT_BRIDGE="1",
                   GIO_USE_VFS="local", TEST_SCALE=str(scale), TEST_NIRI=f"""output "winit" {{ scale {scale}; }}
layout {{ default-column-width {{ proportion 1.0; }}; }}
""")
        sp.run(["xvfb-run", "-a", "-s", "-screen 0 1280x800x24", "dbus-run-session", "--",
                "/usr/bin/python3", __file__, "--isolated", bins / "delulud"],
               env=env, check=True, timeout=90)


def mouse(display):
    """The user's own mouse, as the nested compositor receives it."""
    x, xt = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = ctypes.c_void_p
    link = ctypes.c_void_p(x.XOpenDisplay(display.encode()))

    def move(px, py):
        xt.XTestFakeMotionEvent(link, -1, int(px), int(py), 0)
        x.XFlush(link)
    return move


def test(home, daemon):
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, Gtk

    move = mouse(os.environ["TEST_DISPLAY"])
    env = dict(os.environ, XDG_CONFIG_HOME=str(home / "config"),
               XDG_DATA_HOME=str(home / "data"))

    def pump(seconds=0.):
        end = time.monotonic() + seconds
        while True:
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            if time.monotonic() >= end:
                return
            time.sleep(.002)

    screen = json.loads(sp.check_output(["niri", "msg", "-j", "outputs"]))["winit"]
    assert screen["logical"]["scale"] == float(os.environ["TEST_SCALE"]), screen

    def layers():
        rows = json.loads(sp.check_output(["niri", "msg", "-j", "layers"]))
        return [r for r in rows if r["namespace"] == "delulu-pointer"]

    # A drawing area over a text field. It keeps every event it receives.
    window, box = Gtk.Window(), Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    area, entry = Gtk.DrawingArea(), Gtk.Entry()
    seen, ink = [], []
    area.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK
                    | Gdk.EventMask.POINTER_MOTION_MASK | Gdk.EventMask.SCROLL_MASK)

    def press(_, e):
        seen.append(("press", e.button, e.x, e.y, int(e.type)))
        ink.append([(e.x, e.y)])

    def motion(_, e):
        if e.state & Gdk.ModifierType.BUTTON1_MASK and ink:
            ink[-1].append((e.x, e.y))
            area.queue_draw()

    def draw(_, c):
        c.set_source_rgb(1, 1, 1)
        c.paint()
        c.set_source_rgb(1, 0, 0)
        c.set_line_width(6)
        for line in ink:
            for x, y in line:
                c.line_to(x, y)
            c.stroke()

    area.connect("button-press-event", press)
    area.connect("button-release-event", lambda _, e: seen.append(("release", e.button, e.x, e.y)))
    area.connect("motion-notify-event", motion)
    area.connect("scroll-event", lambda _, e: seen.append(("scroll", e.direction)))
    area.connect("draw", draw)
    box.pack_start(area, True, True, 0)
    box.pack_end(entry, False, False, 0)
    window.add(box)
    window.set_decorated(False)
    window.show_all()
    keys = []
    window.connect("key-press-event", lambda _, e: keys.append(
        (Gdk.keyval_name(e.keyval), int(e.state) & 0xd)) and False)
    pump(.6)

    with sp.Popen([daemon, "daemon"], env=env) as server:
        def start(*args):
            return sp.Popen([daemon, "pointer", *map(str, args)], env=env, text=True,
                            stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.PIPE)

        def hand(*args, during=None, fails=None):
            with start(*args) as p:
                while p.poll() is None:
                    pump(.003)
                    if during:
                        during()
                out, err = p.communicate()
            pump(.35 if fails else .05)
            if fails:
                assert p.returncode and fails in err, (out, err)
                return None
            assert p.returncode == 0, err
            return json.loads(out)

        def pixel(shot, x, y):
            from gi.repository import GdkPixbuf
            image = GdkPixbuf.Pixbuf.new_from_file(shot["picture"])
            assert (image.get_width(), image.get_height()) == (shot["width"], shot["height"])
            at = y * image.get_rowstride() + x * image.get_n_channels()
            return tuple(image.get_pixels()[at:at + 3])

        try:
            for _ in range(100):
                if (home / "delulu-talks/daemon.sock").exists():
                    break
                pump(.05)
            hand("click", 5, 5, fails="Look at a window first")
            shot = hand("look")
            size = window.get_size()
            assert (shot["width"], shot["height"]) == tuple(size), (shot, size)
            assert layers()[0]["keyboard_interactivity"] == "None"
            assert not seen, "looking moved the mouse"
            assert Path(shot["picture"]).stat().st_mode & 0o77 == 0

            hand("click", 200, 150)
            hand("click", 210, 160, "right")
            hand("click", 220, 170, 2)
            presses = [s for s in seen if s[0] == "press"]
            for (_, button, x, y, _), want in zip(presses, [(1, 200, 150), (3, 210, 160), (1, 220, 170)]):
                assert button == want[0] and abs(x - want[1]) < .6 and abs(y - want[2]) < .6, presses
            assert presses[-1][4] == int(Gdk.EventType._2BUTTON_PRESS), presses
            print("Clicks land on the exact pixel, and the pointer shows without input OK")

            ink.clear()
            square = [[300, 100], [500, 100], [500, 300], [300, 300], [300, 100]]
            shot = hand("drag", json.dumps([square, [[400, 200]]]))
            assert len(ink) == 2, len(ink)
            for want in square:
                assert min(abs(x - want[0]) + abs(y - want[1]) for x, y in ink[0]) < 1.5, want
            stray = max(min(abs(x - 300), abs(x - 500), abs(y - 100), abs(y - 300)) for x, y in ink[0])
            assert stray < 1, stray
            assert len(ink[0]) > 40
            assert pixel(shot, 400, 100) == (255, 0, 0) and pixel(shot, 340, 160) == (255, 255, 255)
            print("A drag follows its line and shows in the next picture OK", len(ink[0]), "moves")

            hand("scroll", 300, 300, 3)
            hand("scroll", 300, 300, -1)
            assert [s[1] for s in seen if s[0] == "scroll"].count(Gdk.ScrollDirection.DOWN) == 3

            height = size[1] - 12
            hand("click", 100, height)
            text = "Kat & Muis: “één” ~/x_1 🌊 ñ"
            hand("type", text)
            assert entry.get_text() == text, entry.get_text()
            keys.clear()
            hand("key", "ctrl+a")
            hand("key", "BackSpace")
            assert entry.get_text() == "", entry.get_text()
            assert ("a", 4) in keys, keys
            hand("key", "super+q", fails="Use ctrl, shift or alt")
            print("Text, accents, emoji and shortcuts OK")

            # The user grabs the mouse in the middle of a stroke.
            seen.clear()
            shot = hand("mark", json.dumps([{"ring": [380, 380, 80, 60], "text": "Click here"},
                                            {"arrow": [500, 470, 460, 445]}]), 1)
            ring = pixel(shot, 420, 374)
            assert ring[0] > 200 and ring[1] < 130, ring
            assert pixel(shot, 420, 410) == (255, 255, 255), "the ring covers what it marks"
            assert not seen, "a mark moved the mouse"
            assert len(layers()) == 2
            assert all(l["keyboard_interactivity"] == "None" for l in layers())
            pump(1.6)
            assert not layers()
            hand("look")
            hand("mark", json.dumps([{"ring": [380, 380, 80, 60]}]))
            hand("click", 420, 380)
            assert [s[0] for s in seen] == ["press", "release"], seen
            assert len(layers()) == 1
            print("Marks point something out, let clicks through and go away OK")

            long = json.dumps([[[60, 60], [560, 60], [60, 120], [560, 120], [60, 180], [560, 180]]] * 3)
            seen.clear()
            began = [None]

            def grab():
                if any(s[0] == "press" for s in seen):
                    began[0] = began[0] or time.monotonic()
                    move(200 + (time.monotonic() - began[0]) * 300, 420)
            hand("drag", long, during=grab, fails="The user moved the mouse")
            assert seen[-1][0] == "release" and len([s for s in seen if s[0] == "press"]) == 1, seen
            assert not layers()
            print("The user's mouse takes over and nothing stays held OK")

            pump(1)
            hand("look")
            seen.clear()
            stopped = []

            def stop():
                if not stopped and any(s[0] == "press" for s in seen):
                    pump(.2)
                    stopped.append(time.monotonic())
                    sp.run([daemon, "stop-all"], env=env, check=True, timeout=6)
            hand("drag", long, during=stop, fails="Stopped")
            assert time.monotonic() - stopped[0] < 1, "slow to stop"
            assert seen[-1][0] == "release", seen
            pump(.2)
            assert not layers()

            hand("look")
            other = Gtk.Window()
            seen.clear()

            def switch():
                if any(s[0] == "press" for s in seen) and not other.get_visible():
                    other.show_all()
            hand("drag", long, during=switch, fails="Another window is in front")
            print("Stop all and a window change let go as well OK")
        finally:
            server.terminate()


if __name__ == "__main__":
    if sys.argv[1:2] == ["--isolated"]:
        os.environ["TEST_DISPLAY"] = os.environ["DISPLAY"]
        harness = runpy.run_path(str(Path(__file__).with_name("dive_niri.py")))
        harness["isolated"](Path(sys.argv[2]), test)
    else:
        run()
