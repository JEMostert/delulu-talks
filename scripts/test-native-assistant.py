"""Linux release smoke test under private Xvfb and D-Bus. Requires xprop."""
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time


def isolated(bins):
    home = Path(os.environ["HOME"])
    if (home != Path(os.environ["XDG_RUNTIME_DIR"]) or home.parent != Path("/tmp")
            or not home.name.startswith("delulu-native-") or os.getenv("WAYLAND_DISPLAY")):
        raise RuntimeError("Run through the isolated launcher")
    app = sp.Popen([bins / "delulu-talks"])

    def call(request):
        result = sp.check_output([bins / "delulud", "tasks", "@stdin"],
                                 input=json.dumps(request).encode(), timeout=5)
        return json.loads(result)

    try:
        until = time.monotonic() + 20
        while not (home / "delulu-talks/daemon.sock").is_socket():
            assert time.monotonic() < until and app.poll() is None
            time.sleep(0.1)
        assert call({"op": "list"})["workers"] == 2
        text = "Private draft from the CLI"
        call({"op": "submit", "job": {"kind": "draft", "text": text}})
        while time.monotonic() < until:
            row = call({"op": "list"})["tasks"][0]
            title = sp.run(["xprop", "-name", "Delulu", "_NET_WM_NAME"],
                           capture_output=True, timeout=3)
            if row["status"] == "done" and b'"Delulu"' in title.stdout:
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("Timed out waiting for the Delulu window and draft")
        draft = Path(row["result"])
        assert draft.parent == home / "data/delulu-talks/assistant"
        assert draft.read_text() == text
        assert app.poll() is None
        print("Verified native Delulu window, in-app socket, CLI and saved draft.")
    finally:
        app.terminate()
        app.wait(timeout=10)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        root = Path(__file__).resolve().parents[1]
        bins = Path(os.environ.get("DELULU_BIN_DIR", root / "target/release")).resolve()
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="delulu-native-") as home:
            env = dict(HOME=home, PATH="/usr/bin:/bin", XDG_RUNTIME_DIR=home,
                       XDG_CONFIG_HOME=home + "/config", XDG_DATA_HOME=home + "/data",
                       XDG_CACHE_HOME=home + "/cache", DELULU_NO_PORTALS="1",
                       LANG="C.UTF-8", LIBGL_ALWAYS_SOFTWARE="1", GDK_BACKEND="x11",
                       WEBKIT_DISABLE_DMABUF_RENDERER="1", NO_AT_BRIDGE="1", GIO_USE_VFS="local")
            sp.run(["xvfb-run", "-a", "dbus-run-session", "--", sys.executable,
                    __file__, "--isolated", bins], env=env, timeout=45, check=True)
    elif len(sys.argv) == 3 and sys.argv[1] == "--isolated":
        isolated(Path(sys.argv[2]))
    else:
        sys.exit("Run this script without arguments")
