#!/usr/bin/env python3
"""Compare installed STT models through the local delulu-dictation bench example."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import wave

from stt_metrics import errors, words


def contains(tokens, phrase):
    parts = words(phrase)
    return bool(parts) and any(tokens[i:i + len(parts)] == parts for i in range(len(tokens)))


def read_corpus(directory):
    manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
    if not isinstance(manifest, list) or not manifest:
        raise ValueError("manifest.json must be a non-empty array")
    cases = {}
    for case in manifest:
        if not isinstance(case, dict) or not {"id", "language", "reference"} <= case.keys():
            raise ValueError("each case needs id, language and reference")
        name, language, ref = case["id"], case["language"], case["reference"]
        if not isinstance(name, str) or not re.fullmatch(r"[\w.-]+", name) or name in cases:
            raise ValueError(f"invalid or duplicate case id: {name!r}")
        if language is not None and (not isinstance(language, str) or not language.strip()):
            raise ValueError(f"{name}: use a language label or null for silence")
        if not isinstance(ref, str) or (language is None and ref != ""):
            raise ValueError(f"{name}: expected reference text or an empty string for silence")
        reference = words(ref)
        if language is not None and not reference:
            raise ValueError(f"{name}: speech must have at least one reference word")
        for field in ("terms", "negations"):
            phrases = case.setdefault(field, [])
            if not isinstance(phrases, list) or any(
                not isinstance(p, str) or not contains(reference, p) for p in phrases
            ):
                raise ValueError(f"{name}: {field} must list phrases in the reference")

        path = directory / f"{name}.wav"
        with wave.open(str(path)) as audio:
            if (audio.getnchannels(), audio.getsampwidth(), audio.getframerate()) != (1, 2, 16000):
                raise ValueError(f"{path}: expected mono 16 kHz PCM16")
            case["audio_seconds"] = audio.getnframes() / 16000
        case["sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        cases[name] = case
    return cases


def parse_bench(stdout, cases, repetitions):
    """Match the ordered WAV arguments exactly. Keep trailing empty TSV fields."""
    backend = None
    rows = []
    for line in stdout.splitlines():
        if line.startswith("backend: "):
            backend = line.removeprefix("backend: ")
        elif line and not line.startswith("summary: "):
            fields = line.split("\t", 3)
            if len(fields) != 4 or not re.fullmatch(r"[0-9]+ ms", fields[2]):
                raise ValueError(f"invalid bench TSV at request {len(rows) + 1}")
            rows.append(fields)

    expected = list(cases) * repetitions
    if len(rows) != len(expected):
        raise ValueError(f"expected {len(expected)} bench rows, got {len(rows)}")
    runs = []
    for i, (name, (filename, detected, latency, text)) in enumerate(zip(expected, rows)):
        if filename != f"{name}.wav":
            raise ValueError(f"request {i + 1}: expected {name}.wav, got {filename!r}")
        run = {
            "id": name, "repetition": i // len(cases) + 1,
            "detected_language": detected, "worker_ms": int(latency.removesuffix(" ms")),
            "text": text,
        }
        case = cases[name]
        if case["language"] is not None:
            run.update(errors(case["reference"], text))
            tokens = words(text)
            for field in ("terms", "negations"):
                run[f"missing_{field}"] = [p for p in case[field] if not contains(tokens, p)]
        runs.append(run)
    return backend, runs


def timing(runs):
    times = sorted(r["worker_ms"] for r in runs)
    return {
        "requests": len(times),
        "p50_ms": statistics.median(times) if times else None,
        "p95_ms": times[math.ceil(0.95 * len(times)) - 1] if times else None,
    }


def speech_metrics(runs, cases):
    edits = sum(r["word_errors"] for r in runs)
    total = sum(r["reference_words"] for r in runs)
    metrics = {
        **timing(runs), "word_errors": edits, "reference_words": total,
        "wer": edits / total if total else None,
    }
    for field in ("terms", "negations"):
        expected = sum(len(cases[r["id"]][field]) for r in runs)
        missed = sum(len(r[f"missing_{field}"]) for r in runs)
        metrics[field] = {"matched": expected - missed, "expected": expected}
    return metrics


def summarize(backend, runs, cases):
    speech = []
    silence = []
    groups = {}
    for run in runs:
        language = cases[run["id"]]["language"]
        if language is None:
            silence.append(run)
        else:
            speech.append(run)
            groups.setdefault(language, []).append(run)
    return {
        "backend": backend,
        "speech": speech_metrics(speech, cases),
        "by_language": {lang: speech_metrics(rows, cases) for lang, rows in groups.items()},
        "silence": {
            **timing(silence),
            "false_positives": sum(bool(r["text"].strip()) for r in silence),
        },
        "runs": runs,
    }


def benchmark(args):
    cases = read_corpus(args.corpus)
    paths = [args.corpus / f"{name}.wav" for name in cases] * args.repetitions
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        raise ValueError("choose an empty directory for results")
    results = {
        "repetitions": args.repetitions,
        "parakeet_shelf_supplied": "DELULU_PARAKEET_SHELF" in os.environ,
        "delulu_allowed": os.environ.get("DELULU_ALLOWED", "nl,en"),
        "cases": list(cases.values()), "engines": {},
    }
    for index, engine in enumerate(args.engines, 1):
        print(f"Running {engine} ({index}/{len(args.engines)})", flush=True)
        stdout = args.output / f"engine-{index}.stdout"
        stderr = args.output / f"engine-{index}.stderr"
        with stdout.open("wb") as out, stderr.open("wb") as err:
            result = subprocess.run([args.bench.resolve(), engine, *paths], stdout=out, stderr=err)
        if result.returncode:
            raise ValueError(f"{engine} exited with {result.returncode}, see {stderr}")
        backend, runs = parse_bench(stdout.read_text(encoding="utf-8"), cases, args.repetitions)
        results["engines"][engine] = summarize(backend, runs, cases)
    path = args.output / "summary.json"
    path.write_text(json.dumps(results, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus", type=Path, required=True, help="manifest.json and matching WAVs")
    parser.add_argument("--bench", type=Path, default=Path("target/release/examples/bench"))
    parser.add_argument("--engines", nargs="+", required=True, metavar="MODEL_ID")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--output", type=Path, required=True, help="new or empty directory")
    args = parser.parse_args()
    if args.repetitions < 1:
        parser.error("--repetitions must be positive")
    if len(set(args.engines)) != len(args.engines):
        parser.error("engine IDs must be unique")
    try:
        benchmark(args)
    except (OSError, EOFError, wave.Error, ValueError) as error:
        parser.exit(1, f"benchmark failed: {error}\n")


if __name__ == "__main__":
    main()
