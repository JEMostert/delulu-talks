"""Measure the first Tasks request and a durable edit with a full synthetic history."""
import json
import os
from pathlib import Path
import statistics
import subprocess as sp
import sys
import tempfile
import time

daemon = Path(sys.argv[1] if len(sys.argv) > 1 else "target/release/delulud").resolve()


def measure(tmp):
    folder = tmp / "data/delulu-talks/assistant"
    folder.mkdir(mode=0o700, parents=True)
    env = dict(PATH=os.environ["PATH"], HOME=str(tmp), XDG_DATA_HOME=str(tmp / "data"),
               XDG_RUNTIME_DIR=str(tmp), DELULU_DAEMON="0")
    tasks = [dict(id=str(n), job=dict(kind="transcribe", path="/example.wav"),
                  title="Transcribe meeting", resource="speech", status="done", progress=100,
                  created=n, detail="Finished", result="A line of text. " * 2048, depends=[])
             for n in range(100)]
    (folder / "queue.json").write_text(json.dumps(dict(workers=2, tasks=tasks, workflows=[])))
    proc = sp.Popen([daemon, "daemon"], env=env, stderr=sp.DEVNULL)

    def call(request):
        start = time.monotonic_ns()
        output = sp.check_output([daemon, "tasks", json.dumps(request)], env=env, timeout=30)
        elapsed = (time.monotonic_ns() - start) / 1e6
        assert len(json.loads(output)["tasks"]) == 100
        return elapsed

    try:
        until = time.monotonic() + 10
        while not (tmp / "delulu-talks/daemon.sock").exists():
            assert time.monotonic() < until and proc.poll() is None
            time.sleep(0.01)
        first = call({"op": "list"})
        edit = call({"op": "workers", "count": 3})
        saved = json.loads((folder / "queue.json").read_bytes())
        assert saved["workers"] == 3 and saved["tasks"][-1]["result"] == tasks[-1]["result"]
        return first, edit
    finally:
        proc.terminate()
        proc.wait(timeout=10)


if __name__ == "__main__":
    samples = []
    for _ in range(5):
        with tempfile.TemporaryDirectory(prefix="delulu-queue-", dir="/tmp") as directory:
            samples.append(measure(Path(directory)))
    for label, series in zip(["first list", "durable edit"], zip(*samples)):
        print(f"{label} median {statistics.median(series):.2f} ms", [round(x, 2) for x in series])
