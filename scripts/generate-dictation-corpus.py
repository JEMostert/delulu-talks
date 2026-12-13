#!/usr/bin/env python3
"""Generate a small, local 16 kHz PCM16 corpus with eSpeak NG and ffmpeg."""

import argparse
import json
from pathlib import Path
import subprocess
import wave


# Switch voices at clause boundaries for the mixed cases.
CASES = [
    ("m-en-short", [
        ("en-us", "Please move the meeting to Thursday at half past three."),
    ], [], []),
    ("m-nl-short", [
        ("nl", "Verplaats de vergadering naar donderdag om half vier."),
    ], [], []),
    ("m-en-code", [
        ("en-us", "Review the GitHub pull request for the Vulkan backend. Do not merge it yet."),
    ], ["GitHub", "pull request", "Vulkan"], ["not"]),
    ("m-nl-code", [
        ("nl", "Controleer de Python code en verwijder het JSON bestand niet."),
    ], ["Python", "JSON"], ["niet"]),
    ("m-en-test", [
        ("en-us", "Never skip the Rust tests when updating the Linux kernel."),
    ], ["Rust", "Linux"], ["never"]),
    ("m-nl-test", [
        ("nl", "Maak geen nieuwe branch voordat de tests in Docker klaar zijn."),
    ], ["branch", "Docker"], ["geen"]),
    ("mixed-nl-en", [
        ("nl", "Sla de wijzigingen op."),
        ("en-us", "Do not push the TypeScript changes to GitHub."),
    ], ["TypeScript", "GitHub"], ["not"]),
    ("mixed-en-nl", [
        ("en-us", "Check the Python logs."),
        ("nl", "Start de server niet opnieuw."),
    ], ["Python", "server"], ["niet"]),
    ("silence", [], [], []),
]


def synthesize(voice, text):
    wav = subprocess.run(
        ["espeak-ng", "--stdout", "-v", voice, "-s", "160", text],
        stdout=subprocess.PIPE, check=True,
    ).stdout
    return subprocess.run(
        ["ffmpeg", "-v", "error", "-f", "wav", "-i", "pipe:0",
         "-ar", "16000", "-ac", "1", "-f", "s16le", "pipe:1"],
        input=wav, stdout=subprocess.PIPE, check=True,
    ).stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path, help="new or empty directory")
    args = parser.parse_args()
    args.corpus.mkdir(parents=True, exist_ok=True)
    if any(args.corpus.iterdir()):
        parser.error("choose an empty directory for the synthetic corpus")

    manifest = []
    for case_id, segments, terms, negations in CASES:
        language = None
        if segments:
            language = segments[0][0].split("-")[0] if len(segments) == 1 else "mixed"
            pcm = b"".join(synthesize(*segment) for segment in segments)
        else:
            pcm = bytes(3 * 16000 * 2)
        with wave.open(str(args.corpus / f"{case_id}.wav"), "wb") as audio:
            audio.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
            audio.writeframes(pcm)
        manifest.append({
            "id": case_id, "language": language,
            "reference": " ".join(text for _, text in segments),
            "terms": terms, "negations": negations,
            "source": "espeak-ng at 160 wpm" if segments else "3s digital silence",
        })
    path = args.corpus / "manifest.json"
    path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(path)


if __name__ == "__main__":
    main()
