"""Opt-in local speech and task smoke test. Never opens a mic, window or player."""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

root = Path(__file__).resolve().parents[1]
bin_dir = Path(os.environ.get("DELULU_BIN_DIR", root / "target/debug")).resolve()
daemon = bin_dir / "delulud"
engine = Path(os.environ.get("DELULU_ENGINE", bin_dir / "delulu-engine")).resolve()
models = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "delulu-talks/models"


def smoke(tmp):
    # Share only read-only model assets. No settings, user recordings or data.
    data = tmp / "data/delulu-talks"
    data.mkdir(parents=True)
    (data / "models").symlink_to(models, target_is_directory=True)
    config = tmp / "config/delulu-talks"
    config.mkdir(parents=True)
    (config / "settings.json").write_text(json.dumps({"model": "parakeet-ultra-q8_0"}))
    env = dict(os.environ, XDG_DATA_HOME=str(data.parent), XDG_CONFIG_HOME=str(config.parent),
               XDG_RUNTIME_DIR=str(tmp), DELULU_ENGINE=str(engine), DELULU_DAEMON="0")
    for key in ["DISPLAY", "WAYLAND_DISPLAY", "NIRI_SOCKET", "DBUS_SESSION_BUS_ADDRESS"]:
        env.pop(key, None)
    audio = tmp / "meeting.wav"
    sp.run([engine, "tts", "--once", "--model-dir", models / "supertonic-3",
            "--voice", "F1", "--lang", "en", "--out", tmp / "voice.wav",
            "The meeting is over. We will book the room tomorrow."],
           check=True, env=env, timeout=90)
    sp.run(["ffmpeg", "-v", "error", "-i", tmp / "voice.wav", "-ar", "16000", "-ac", "1",
            "-c:a", "pcm_s16le", audio], check=True, env=env, timeout=15)
    project = tmp / "fixture"
    project.mkdir()
    (project / "Cargo.toml").write_text("""[package]
name = "fixture"
version = "0.1.0"
edition = "2021"
[lib]
path = "lib.rs"
[workspace]
""")
    (project / "lib.rs").write_text("#[test] fn addition() { assert_eq!(2 + 2, 4) }")
    sp.run(["cargo", "generate-lockfile", "--offline"], cwd=project, check=True, env=env)
    proc = sp.Popen([daemon, "daemon"], env=env)

    def call(request):
        result = sp.run([daemon, "tasks", "@stdin"], input=json.dumps(request), text=True,
                        stdout=sp.PIPE, check=True, env=env, timeout=12)
        return json.loads(result.stdout)

    try:
        until = time.monotonic() + 120
        while not (tmp / "delulu-talks/daemon.sock").exists():
            assert time.monotonic() < until and proc.poll() is None
            time.sleep(0.05)
        first = call({"op": "workflow", "audio": str(audio), "project": str(project),
                      "trusted": True, "remember": "team meeting"})
        assert len(first["submitted"]) == 4
        assert sum(t["status"] == "running" for t in first["tasks"]) == 2
        while time.monotonic() < until:
            state = call({"op": "list"})
            if all(t["status"] != "running" for t in state["tasks"]):
                break
            time.sleep(0.1)
        assert all(t["status"] == "done" for t in state["tasks"]), state
        report = Path(state["tasks"][0]["result"])
        assert report.parent == data / "assistant"
        text = report.read_text().lower()
        assert "1 passed" in text and "book the room" in text.split("## project tests")[0], text
        print("Verified local speech, concurrent Cargo tests, action items and report readback.")
    finally:
        proc.terminate()
        proc.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="delulu-assistant-", dir="/tmp") as directory:
        smoke(Path(directory))
