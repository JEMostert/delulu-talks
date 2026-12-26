"""Opt-in integration test. Start only in an empty, private Xvfb session.

Run from the repo root after building delulu-pill and the desktop paste example.
Never starts an app or sends input on the invoking desktop.
"""
import json
import os
from pathlib import Path
import socket
import subprocess as sp
import sys
import tempfile
import time


def run():
    with tempfile.TemporaryDirectory(prefix="delulu-test-", dir="/tmp") as home:
        env = dict(PATH="/usr/bin:/bin", HOME=home, XDG_RUNTIME_DIR=home,
                   LANG="C.UTF-8", LIBGL_ALWAYS_SOFTWARE="1", NO_AT_BRIDGE="1", GIO_USE_VFS="local")
        sp.run(["xvfb-run", "-a", "dbus-run-session", "--", sys.executable,
                __file__, "--isolated"], env=env, check=True, timeout=40)


def isolated():
    home = Path(os.environ["HOME"])
    if (home != Path(os.environ["XDG_RUNTIME_DIR"]) or home.parent != Path("/tmp")
            or not home.name.startswith("delulu-test-") or not os.environ.get("DISPLAY")
            or any(k in os.environ for k in ("WAYLAND_DISPLAY", "NIRI_SOCKET", "WAYLAND_SOCKET"))):
        raise SystemExit("Expected a fresh Xvfb session")
    config = home / "config.kdl"
    cli = json.dumps(str(Path("target/debug/delulud").resolve(strict=True)))
    config.write_text(
        "hotkey-overlay { skip-at-startup; }\nanimations { off; }\nxwayland-satellite { off; }\n"
        "binds {\n    Mod+Z repeat=false {\n"
        f'        press {{ spawn {cli} "press"; }}\n'
        f'        release {{ spawn {cli} "release"; }}\n'
        "    }\n}\n"
    )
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
            display = sockets[0].name.split(".")[1]
            os.environ.update(WAYLAND_DISPLAY=display, GDK_BACKEND="wayland",
                              NIRI_SOCKET=str(sockets[0]), XDG_CURRENT_DESKTOP="niri")
            del os.environ["DISPLAY"]
            test(home)
        finally:
            niri.terminate()


def binding(home):
    # Check the real shortcut and CLI against a private protocol fixture. The
    # daemon tests cover the other end of the socket with fake speech devices.
    path = home / "delulu-talks" / "daemon.sock"
    path.parent.mkdir()
    with socket.socket(socket.AF_UNIX) as server:
        server.settimeout(3)
        server.bind(str(path))
        server.listen()
        keys = sp.Popen(["wtype", "-M", "alt", "-P", "z", "-s", "200", "-p", "z", "-m", "alt"])
        for down in (True, False):
            with server.accept()[0] as connection:
                connection.settimeout(2)
                with connection.makefile("rb") as stream:
                    hello = json.loads(stream.readline())
                    assert hello["method"] == "hello"
                    result = dict(protocol=hello["params"]["protocol"], daemonVersion="test",
                                  mode="normal", methods=["dictation.key"], dictation=True)
                    connection.sendall((json.dumps(dict(id=hello["id"], result=result)) + "\n").encode())
                    key = json.loads(stream.readline())
                    assert key["method"] == "dictation.key" and key["params"]["pressed"] is down
                    connection.sendall((json.dumps(dict(id=key["id"], result={})) + "\n").encode())
        assert keys.wait(timeout=2) == 0
    print("Niri key down and up reached dictation.key via delulud")


def test(home):
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, Gtk

    def msg(query):
        return json.loads(sp.check_output(["niri", "msg", "-j", query]))

    def pump(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            time.sleep(.005)

    def entry_window():
        window, entry = Gtk.Window(), Gtk.Entry()
        def terminal_paste(widget, event):
            modifiers = Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.SHIFT_MASK
            if (event.state & modifiers == modifiers and event.keyval == Gdk.KEY_V):
                widget.paste_clipboard()
                return True
            return False

        entry.connect("key-press-event", terminal_paste)
        window.add(entry)
        window.show_all()
        entry.grab_focus()
        return window, entry

    window, entry = entry_window()
    pump(.4)
    target = msg("focused-window")
    assert target["pid"] == os.getpid()
    binding(home)
    with sp.Popen(["target/debug/delulu-pill"], stdin=sp.PIPE, text=True) as pill:
        try:
            pill.stdin.write('{"state":"listening","level":0.4}\n')
            pill.stdin.flush()
            pump(.3)
            assert any(layer["namespace"] == "delulu-pill" for layer in msg("layers"))
            assert msg("focused-window")["id"] == target["id"]
            for chord in ("ctrl-v", "shift-insert", "ctrl-shift-v", "reject"):
                entry.set_text("")
                with sp.Popen(["target/debug/examples/paste", "Test café", "ctrl-v" if chord == "reject" else chord],
                              stdout=sp.PIPE, stderr=sp.PIPE, text=True) as paste:
                    try:
                        assert "Focus the target" in paste.stderr.readline()
                        assert "Target captured" in paste.stderr.readline()
                        if chord == "reject":
                            second, other = entry_window()
                        pump(1.0)
                        result, errors = paste.communicate(timeout=2)
                        print(chord, result.strip(), repr(entry.get_text()), errors)
                        assert paste.returncode == 0
                        if chord == "reject":
                            assert msg("focused-window")["id"] != target["id"]
                            assert "CopiedOnly" in result and not other.get_text() and not entry.get_text()
                        else:
                            assert "Pasted" in result and entry.get_text() == "Test café"
                    finally:
                        if paste.poll() is None:
                            paste.terminate()
        finally:
            pill.stdin.close()
            pill.wait(timeout=2)


if __name__ == "__main__":
    if sys.argv[1:] == ["--isolated"]:
        isolated()
    else:
        run()
