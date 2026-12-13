"""Offline CLI tests. No models, Rust build, GPU or network required."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import wave

SCRIPTS = Path(__file__).resolve().parent
CASES = [
    {"id": "short", "language": "nl", "reference": "Nee."},
    {"id": "long", "language": "nl", "reference": "Open Git niet.", "terms": ["Git"],
     "negations": ["niet"]},
    {"id": "code", "language": "en", "reference": "Review the pull request.",
     "terms": ["pull request"]},
    {"id": "switch", "language": "mixed", "reference": "Café open"},
    {"id": "quiet", "language": None, "reference": ""},
]

# A stand-in for crates/dictation/examples/bench.rs. The second pass is perfect.
FAKE_BENCH = '''#!/usr/bin/env python3
from pathlib import Path
import sys

engine, *paths = sys.argv[1:]
print("backend: fixture: " + engine)
if engine == "failed":
    sys.exit("worker failed")
clips = {
    "short": ("de", 10, "", "nee"),
    "long": ("nl", 30, "Open GitHub.", "OPEN Git, niet!"),
    "code": ("en", 40, "Review the poll request", "Review the pull-request"),
    "switch": ("auto", 50, "Cafe\\u0301\\topen", "Café open"),
    "quiet": ("auto", 0, "!", ""),
}
for index, path in enumerate(paths):
    name = Path(path).stem
    repeat = index // len(clips)
    language, ms, first, second = clips[name]
    if engine == "missing" and index == 0:
        continue
    filename = "wrong.wav" if engine == "wrong" else Path(path).name
    timing = "bad" if engine == "broken" else f"{ms + repeat * 10} ms"
    text = second if repeat or engine == "perfect" else first
    print(filename, language, timing, text, sep="\\t")
print("summary: en 0/0, nl 0/0, median 0.0 ms")
'''


class DictationBenchmark(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.bench = self.root / "fake bench"
        self.bench.write_text(FAKE_BENCH, encoding="utf-8")
        self.bench.chmod(0o700)
        self.corpus = self.root / "test corpus"
        self.corpus.mkdir()
        (self.corpus / "manifest.json").write_text(json.dumps(CASES))
        for case in CASES:
            with wave.open(str(self.corpus / (case["id"] + ".wav")), "wb") as wav:
                wav.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
                wav.writeframes(bytes(320))

    def compare(self, *engines, repetitions=2):
        output = self.root / engines[0]
        result = subprocess.run(
            [sys.executable, SCRIPTS / "bench-dictation.py", "--bench", self.bench,
             "--engines", *engines, "--repetitions", str(repetitions),
             "--corpus", self.corpus, "--output", output],
            text=True, capture_output=True,
        )
        return result, output / "summary.json"

    def test_comparison(self):
        result, path = self.compare("baseline", "perfect", "new-id")
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(path.read_text())
        self.assertEqual(summary["repetitions"], 2)
        engines = summary["engines"]
        self.assertEqual(list(engines), ["baseline", "perfect", "new-id"])
        self.assertEqual(engines["perfect"]["speech"]["wer"], 0)
        model = engines["baseline"]
        self.assertEqual(model["backend"], "fixture: baseline")
        self.assertEqual(len(model["runs"]), 10)
        self.assertEqual(model["runs"][0]["detected_language"], "de")
        self.assertEqual(model["runs"][1]["missing_terms"], ["Git"])
        self.assertEqual(model["runs"][1]["missing_negations"], ["niet"])
        self.assertEqual(model["runs"][3]["text"], "Cafe\u0301\topen")
        self.assertEqual(model["runs"][5]["repetition"], 2)
        nl = model["by_language"]["nl"]
        self.assertEqual(nl["wer"], 3 / 8)
        self.assertEqual(nl["p50_ms"], 25)
        self.assertEqual(nl["p95_ms"], 40)
        self.assertEqual(model["by_language"]["mixed"]["wer"], 0)
        self.assertEqual(model["by_language"]["en"]["wer"], 1 / 8)
        speech = model["speech"]
        self.assertEqual(speech["wer"], 4 / 20)
        self.assertEqual(speech["terms"], {"matched": 2, "expected": 4})
        self.assertEqual(speech["negations"], {"matched": 1, "expected": 2})
        self.assertEqual(speech["p50_ms"], 40)
        self.assertEqual(speech["p95_ms"], 60)
        self.assertEqual(model["silence"], {
            "requests": 2, "false_positives": 1, "p50_ms": 5, "p95_ms": 10,
        })

    def test_p95_nearest_rank_excludes_largest_of_twenty_requests(self):
        result, path = self.compare("single", repetitions=5)
        self.assertEqual(result.returncode, 0, result.stderr)
        model = json.loads(path.read_text())["engines"]["single"]
        self.assertEqual(model["speech"]["requests"], 20)
        self.assertEqual(model["speech"]["p95_ms"], 80)

    def test_failed_or_partial_results_are_not_scored(self):
        for engine, message in [("failed", "exited"), ("broken", "invalid bench TSV"),
                                ("missing", "expected 10 bench rows"), ("wrong", "expected short.wav")]:
            with self.subTest(engine=engine):
                result, path = self.compare(engine)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertFalse(path.exists())
                self.assertTrue((path.parent / "engine-1.stdout").exists())

    def test_reject_invalid_inputs_before_running(self):
        result, _ = self.compare("zero", repetitions=0)
        self.assertIn("must be positive", result.stderr)
        result, _ = self.compare("dup", "dup")
        self.assertIn("must be unique", result.stderr)
        (self.corpus / "manifest.json").write_text(json.dumps(CASES * 2))
        result, path = self.compare("duplicate")
        self.assertIn("duplicate case id", result.stderr)
        self.assertFalse(path.parent.exists())

    @unittest.skipUnless(shutil.which("espeak-ng") and shutil.which("ffmpeg"),
                         "needs local espeak-ng and ffmpeg")
    def test_synthetic_corpus(self):
        corpus = self.root / "synthetic"
        other = self.root / "second"
        for directory in (corpus, other):
            subprocess.run([sys.executable, SCRIPTS / "generate-dictation-corpus.py", directory],
                           check=True, stdout=subprocess.PIPE)
        for path in corpus.iterdir():
            self.assertEqual(path.read_bytes(), (other / path.name).read_bytes(), path.name)
        manifest = json.loads((corpus / "manifest.json").read_text())
        self.assertEqual({c["language"] for c in manifest}, {"nl", "en", "mixed", None})
        for case in manifest:
            with wave.open(str(corpus / (case["id"] + ".wav"))) as wav:
                self.assertEqual(wav.getparams()[:3], (1, 2, 16000))
                data = wav.readframes(wav.getnframes())
                if case["language"] is None:
                    self.assertEqual(data, bytes(96000))
                else:
                    self.assertTrue(any(data))


if __name__ == "__main__":
    unittest.main()
