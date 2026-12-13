# Five speech models on the same recordings

**For Dutch and mixed technical dictation, try Cohere Transcribe 2.** Its full 2.35 GB download gave the fewest word errors on those two sets. Nano (528 MB) also improved on both Whisper models in these sets. Parakeet Ultra remains a good choice for quick replies and vocabulary hints. Whisper stays the default because it supports recent context and a custom language list. No existing choice changes on update.

## Accuracy before cleanup

Lower word error rate (WER) is better. The first two columns cover 280 human recordings each. The mixed column covers 72 synthetic sentences with technical names and other terms. Matches count complete normalized phrases. False positives count clips where the engine returned any text for breathing, typing, mouse clicks or room tone.

| Model | Dutch | English | Mixed | Terms matched | False positives |
|---|---:|---:|---:|---:|---:|
| Cohere Transcribe 2 | 5.21% | 5.50% | 4.29% | 114/125 | 0/108 |
| Cohere Transcribe 2 Nano | 6.53% | 6.24% | 9.09% | 102/125 | 0/108 |
| Parakeet Ultra | 7.61% | 5.50% | 10.98% | 93/125 | 1/108 |
| Whisper Large v3 Turbo | 7.90% | 7.03% | 10.23% | 101/125 | 0/108 |
| Whisper Small | 18.11% | 9.23% | 20.08% | 87/125 | 0/108 |

The full model made 340 Dutch word errors against Whisper Turbo’s 516, a 34% reduction. On English, Cohere and Parakeet Ultra both made 348 errors. Both Cohere models returned a transcript on every spoken clip and stayed silent on all 108 non-speech clips.

On one synthetic Dutch clip, the reference contained “Vulkan backend”. Full Cohere got both words right. Whisper Turbo wrote “Vulcan Bakkent”, Parakeet Ultra wrote “vulkaan bakkend” and Nano wrote “Vulcan bakkend”.

The main comparison used no prompts or vocabulary. In a separate best-case test, Parakeet Ultra had access to a shelf of 89 terms drawn from the mixed references. It matched **100 of 125** terms with **10.10%** WER. A real shelf may have less coverage.

### Read and spontaneous speech

Each language includes 180 read [FLEURS](https://huggingface.co/datasets/google/fleurs) clips and 100 [VoxPopuli](https://huggingface.co/datasets/facebook/voxpopuli) clips from parliamentary speech. The noisy set is separate and reuses material with added noise, 30 clips per language.

| Model | FLEURS NL | VoxPopuli NL | FLEURS EN | VoxPopuli EN | Noisy |
|---|---:|---:|---:|---:|---:|
| Cohere Transcribe 2 | 3.38% | 8.38% | 4.20% | 7.79% | 3.29% |
| Cohere Transcribe 2 Nano | 4.93% | 9.30% | 5.17% | 8.13% | 4.57% |
| Parakeet Ultra | 6.62% | 9.34% | 5.39% | 5.70% | 5.99% |
| Whisper Large v3 Turbo | 5.89% | 11.40% | 5.79% | 9.22% | 5.54% |
| Whisper Small | 18.11% | 18.10% | 8.32% | 10.83% | 13.70% |

The intervals below show the full Cohere model's WER minus the other model's WER in percentage points. Negative values favor Cohere. Resample the same clip indices for each pair with replacement 5,000 times within each set and take the middle 95% of the resulting differences. This measures uncertainty across these clips only. Speakers may repeat, and synthetic examples cannot predict performance on your voice.

| Comparison | Dutch | English | Mixed |
|---|---:|---:|---:|
| Cohere minus Parakeet Ultra | -3.05 to -1.77 | -0.59 to +0.60 | -8.98 to -4.59 |
| Cohere minus Whisper Turbo | -3.32 to -2.09 | -2.28 to -0.86 | -9.02 to -3.34 |

## Time to return a transcript

Median / 95th percentile in milliseconds after submitting audio to the loaded worker. Each column covers 20 clips repeated three times per model. The timings include communication with the worker and exclude download, model loading, microphone capture, cleanup and typing. Other GPU workloads were active during testing, so treat these as indicative measurements on one machine.

| Model | ~3 s clip | ~10 s clip | ~30 s clip |
|---|---:|---:|---:|
| Cohere Transcribe 2 | 78 / 96 | 138 / 210 | 318 / 472 |
| Cohere Transcribe 2 Nano | 43 / 51 | 68 / 115 | 180.5 / 217 |
| Parakeet Ultra | 31 / 38 | 71 / 215 | 193 / 397 |
| Whisper Large v3 Turbo | 205 / 288 | 328.5 / 371 | 560.5 / 770 |
| Whisper Small | 96 / 130 | 187.5 / 284 | 458.5 / 797 |

## Method

- Fedora 43, NVIDIA GeForce RTX 5060 Ti, Vulkan, release binaries from `697b4908`. All five model runs reported the same GPU. Model IDs, download sizes and hashes are in the [catalogue](../../../crates/models/src/lib.rs).
- The same 860 WAVs per model (16 kHz, mono, PCM16) cover 560 human clips, 60 noisy copies, 72 synthetic mixed clips, 108 non-speech clips and 60 timing clips. Timing clips are excluded from the accuracy tables. The mixed set includes 60 Dutch-led and 12 English-led sentences. No personal dictation was used.
- [Local benchmark](README.md) with one repetition for accuracy, then three on the timing subset. Whisper auto-detection was limited to Dutch and English. Parakeet and Cohere used their built-in automatic selection across 25 and 14 languages respectively. Cohere used verbatim mode with the app’s speech detector.
- [Scoring](../../../scripts/stt_metrics.py) uses NFKC, lowercase and spaces in place of punctuation and symbols. Divide total word edits by total reference words (6,528 Dutch, 6,326 English, 792 mixed). Numbers and written-out equivalents can differ. The term metric ignores case.
- Corpus fingerprint (SHA-256 of ordered UTF-8 lines, each consisting of the clip ID, one space, the WAV SHA-256 in lowercase hex and LF) is `87a6661ff3409e49a7b054a5a4c770583ec6ba58b5fbea9d32b954a989aeb85e`. The recordings and transcripts are outside the repository. The [voice test](../../speech-engines.md) explains how to compare installed models with your own audio.
