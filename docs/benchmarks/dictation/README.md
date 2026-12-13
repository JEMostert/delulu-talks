# Local dictation benchmark

Compare any installed STT model IDs with the same WAVs through the
[dictation bench example](../../../crates/dictation/examples/bench.rs) and
`delulu-engine stt`. The scripts use Python 3.9+ and the standard library.
They do not download models or upload recordings. Keep results private when
using personal audio. The logs and JSON include transcripts and references.

See the [five-model comparison for v1.9](cohere.md) for Dutch, English, technical terms and silence results.

## Run from the repository root

Build both binaries from the same revision if needed. The offline builds
assume dependencies are cached. Install model files beforehand under
`${XDG_DATA_HOME:-$HOME/.local/share}/delulu-talks/models`.

```sh
cargo build --offline --release -p delulu-engine
cargo build --offline --release -p delulu-dictation --example bench

work=$(mktemp -d)
python3 scripts/generate-dictation-corpus.py "$work/corpus"
DELULU_ENGINE="$PWD/target/release/delulu-engine" DELULU_ALLOWED=nl,en \
  python3 scripts/bench-dictation.py \
    --bench target/release/examples/bench --corpus "$work/corpus" \
    --engines large-v3-turbo-q5_0 parakeet-ultra-q8_0 \
    --repetitions 3 --output "$work/results"
```

Supply one or more distinct IDs supported by the build. The runner starts
one bench process per ID, sequentially, with the full manifest repeated in
order. It includes the first transcription and every subsequent pass. The
example uses automatic language selection without a context prompt. For a
second run with Parakeet phrase boosting, save **Copy shelf** as a UTF-8
file with one term per line. Set `DELULU_PARAKEET_SHELF` to that path for
the command and use another output directory. The report records whether
a shelf was supplied and omits the list itself. Whisper ignores this option. Models
differ in how they use `DELULU_ALLOWED`.

Use an empty directory for each run. Logs are `engine-1.stdout`,
`engine-1.stderr`, etc. in argument order. A nonzero exit, malformed TSV,
missing, extra or out-of-order row fails the comparison before writing
`summary.json`. The TSV format requires a single line per transcript.

## Inputs

The generator uses eSpeak NG (`en-us` and `nl` at 160 words per minute) and
ffmpeg. It makes three English clips, three Dutch clips, two clips that
switch voices between clauses, and three seconds of digital silence.
The coding cases include technical phrases and explicit negations. This
small synthetic set can expose regressions. Use real local recordings to
assess accents, background noise and everyday dictation quality.

For a custom corpus, place one mono 16 kHz PCM16 `<id>.wav` per entry beside
a UTF-8 `manifest.json`. Use unique IDs made of letters, numbers, underscores,
dots or hyphens. Only listed clips are passed to bench.

```json
[
  {"id":"code", "language":"en", "reference":"Do not merge the pull request.",
   "terms":["pull request"], "negations":["not"]},
  {"id":"quiet", "language":null, "reference":""}
]
```

Use a label such as `mixed` for code switching. Reserve `null` and an empty
reference for silence. Optional `terms` and `negations` list expected phrases
in the reference. Each entry checks presence once per pass.

## Reading summary.json

The summary records case metadata, WAV SHA-256 hashes, durations, repetitions,
the allowed language setting and an `engines` object keyed by model ID. Each
engine includes its reported backend and the following fields.

- `runs` retains each transcript, detected language, worker time and pass number.
  Speech rows include edit counts and lists of missed terms and negations.
- `speech` pools speech requests. `by_language` groups the same requests by
  reference language, even when the detected language is wrong. `wer` is
  total word edits divided by total reference words across all passes.
  Normalization follows [compare-stt.py](../../../scripts/compare-stt.py)
  with Unicode NFKC, lowercasing and punctuation and symbols replaced by spaces.
  Numbers and abbreviations have no special treatment.
- `terms` and `negations` give matched and expected counts for contiguous
  normalized words. Review transcripts for added negations, changes in meaning,
  or syntax that normalization discards.
- `silence` counts any non-whitespace output as a false positive and reports
  timing separately. Empty groups have null timings and undefined WER is null.
- `p50_ms` is the median and `p95_ms` uses nearest rank (ceiling of 0.95 × N).
  These are worker round trips measured by Rust after WAV decoding, excluding
  model loading, microphone capture, cleanup and paste. Small groups often
  have a p95 equal to their slowest request.

## Offline verification

```sh
python3 -m unittest -v scripts/test_bench_dictation.py
```

The tests drive a fixture executable without models, GPU or a Rust build.
The generator test checks byte-for-byte repeatability on the same host and
skips when eSpeak NG or ffmpeg is absent. Tool and voice versions may change
the generated audio across hosts. Compare WAV hashes before comparing runs.
