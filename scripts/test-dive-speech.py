"""Opt-in Linux integration test with synthetic audio and a private desktop.

Requires the release binaries, installed Supertonic 3 and Parakeet Ultra Q8,
Niri, Xvfb, a private D-Bus, PipeWire, WirePlumber's policy-only profile and
the Pulse client utilities. No hardware monitor is loaded.
"""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import runpy
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def run():
    bins = Path(os.getenv("DELULU_BIN_DIR", ROOT / "target/release")).resolve()
    data = Path(os.getenv("XDG_DATA_HOME", Path.home() / ".local/share"))
    models = data / "delulu-talks/models"
    with tempfile.TemporaryDirectory(prefix="delulu-dive-", dir="/tmp") as tmp:
        home = Path(tmp)
        env = dict(HOME=tmp, PATH="/usr/bin:/bin", XDG_RUNTIME_DIR=tmp,
                   XDG_CONFIG_HOME=tmp + "/config", XDG_DATA_HOME=tmp + "/data",
                   XDG_CACHE_HOME=tmp + "/cache", NO_AT_BRIDGE="1", GIO_USE_VFS="local",
                   WEBKIT_DISABLE_DMABUF_RENDERER="1", LANG="C.UTF-8",
                   LIBGL_ALWAYS_SOFTWARE="1", DELULU_NO_PORTALS="1",
                   PIPEWIRE_RUNTIME_DIR=tmp, PIPEWIRE_REMOTE="pipewire-0",
                   PULSE_SERVER="unix:" + tmp + "/pulse/native",
                   PULSE_SOURCE="dive.monitor", PULSE_SINK="dive")
        # A fresh cookie for the private server. CPAL reads ~/.pulse-cookie.
        (home / ".pulse-cookie").write_bytes(os.urandom(256))
        local = home / "data/delulu-talks/models"
        local.mkdir(parents=True)
        (local / "parakeet-ultra").symlink_to(models / "parakeet-ultra")
        conf = home / "config/delulu-talks"
        conf.mkdir(parents=True)
        settings = dict(model="parakeet-ultra-q8_0", cleanup=False,
                        microphone="pulseaudio:dive.monitor")
        (conf / "settings.json").write_text(json.dumps(settings))
        (conf / "state.json").write_text('{"firstRunDone":true}')
        sp.run([bins / "delulu-engine", "tts", "--once", "--model-dir",
                models / "supertonic-3", "--voice", "F1", "--lang", "en", "--out",
                home / "sample.wav", "Save draft. The meeting starts tomorrow morning."],
               env=env, check=True, timeout=90)
        sp.run(["xvfb-run", "-a", "dbus-run-session", "--", "/usr/bin/python3",
                __file__, "--isolated", bins], env=env, check=True, timeout=100)


def wait_until(check, delay=8):
    deadline = time.monotonic() + delay
    while not check():
        if time.monotonic() >= deadline:
            raise TimeoutError("Timed out waiting for the private Dive session")
        time.sleep(.04)


def speech(home, binary):
    bins = binary.parent
    if (os.getenv("PULSE_SERVER") != f"unix:{home}/pulse/native"
            or os.getenv("PIPEWIRE_RUNTIME_DIR") != str(home)
            or os.getenv("PIPEWIRE_REMOTE") != "pipewire-0"
            or (home / "pipewire-0").exists() or (home / "pulse/native").exists()):
        raise RuntimeError("Run through the isolated launcher")

    with ExitStack() as stack:
        def launch(args, **kw):
            task = sp.Popen(args, **kw)

            def stop():
                task.terminate()
                try:
                    task.wait(timeout=4)
                except sp.TimeoutExpired:
                    task.kill()
                    task.wait()

            stack.callback(stop)

        def streams(kind):
            rows = sp.check_output(["pactl", "list", "short", kind], text=True)
            return [line.split()[1] for line in rows.splitlines()]

        launch(["pipewire"])
        wait_until(lambda: (home / "pipewire-0").is_socket())
        launch(["wireplumber", "--profile", "policy"])
        launch(["pipewire-pulse"])
        wait_until(lambda: (home / "pulse/native").is_socket())
        sp.run(["pactl", "load-module", "module-null-sink", "sink_name=dive"], check=True)
        wait_until(lambda: streams("sources") == ["dive.monitor"])
        if streams("sinks") != ["dive"] or streams("sources") != ["dive.monitor"]:
            raise RuntimeError("Unexpected device in private audio graph")
        # Tee the JSON cues to a private trace, forwarding readiness unchanged.
        wrapper = home / "helper"
        wrapper.write_text('#!/bin/sh\ntee -a "$HOME/cues" | "$TEST_PILL" "$@"\n')
        wrapper.chmod(0o700)
        env = dict(os.environ, DELULU_PILL=str(wrapper), TEST_PILL=str(binary),
                   DELULU_ENGINE=str(bins / "delulu-engine"))
        app = bins / "delulu-talks"
        log = home / "app.log"
        launch([app, "--dive-check"], env=env, stderr=stack.enter_context(log.open("w")))

        def cues():
            return [json.loads(v) for v in (home / "cues").read_text().splitlines()
                    if v.endswith("}")]

        def cmd(arg):
            sp.run([app, arg], env=env, check=True, timeout=7)

        wait_until(lambda: (home / "cues").is_file() and "status idle" in log.read_text(), 45)
        cmd("--dive")
        wait_until(lambda: any(m["state"] == "listening" for m in cues()))
        sp.run(["paplay", "--device=dive", home / "sample.wav"], check=True, timeout=10)
        time.sleep(.35)
        cmd("--dive")
        wait_until(lambda: any(m["state"] == "attention" for m in cues()), 15)
        assert max(c.get("level", 0) for c in cues()) > .25
        labels = {c.get("label", "") for c in cues()}
        print("Pearl text:", sorted(labels))
        # The pearl may name a state. The transcript stays in the window.
        assert not any(word in label.lower() for label in labels
                       for word in ("meeting", "tomorrow", "morning"))
        reply = sp.check_output([bins / "delulud", "tasks", "@stdin"],
                                input=b'{"op":"list"}', env=env, timeout=6)
        assert not json.loads(reply)["tasks"]
        cmd("--dive")
        wait_until(lambda: streams("source-outputs"))
        sp.run([bins / "delulud", "stop-all"], env=env, check=True, timeout=6)
        wait_until(lambda: not streams("source-outputs"))
        print("Verified voice levels, local transcript review, no submission and mic release.")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        run()
    elif len(sys.argv) == 3 and sys.argv[1] == "--isolated":
        harness = runpy.run_path(str(ROOT / "crates/pill/tests/dive_niri.py"))
        harness["isolated"](Path(sys.argv[2]) / "delulu-pill", speech)
    else:
        sys.exit("Run this script without arguments")
