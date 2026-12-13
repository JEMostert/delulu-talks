# Parakeet Ultra vocabulary

The library stays on transcribe.cpp v0.4.2 and the engine's shared ggml.
[Upstream 35d8617](https://github.com/handy-computer/transcribe.cpp/commit/35d86179759c430925670426f9b5b27d3ce8c4e1)
supplies the offline TDT and RNN-T phrase boost and its native unit test.
The backport omits the term itself from the warning for unencodable text
to keep user vocabulary out of logs. The vendor patch also contains the
existing shared ggml changes described in [vendor/README.md](../../vendor/README.md).

The daemon and desktop pass enabled phrases in shelf order through the worker's
optional `prompt.vocabulary` array. The list uses the same limits as the
vocabulary screen (100 unique terms, 1,500 characters). Cleanup and smart
context can both be off. Whisper still uses the separate `terms` and `sentence`
fields. Parakeet only sees the array, passed to `transcribe_run` for one clip.

The model decides whether to emit a token. Once it starts a phrase, the
decoder adds 3.0 to the score of each matching continuation. A broken match
loses its unfinished bonus. This favors plausible spellings without forcing
a replacement. Streaming and CTC heads do not use this boost.

## Verification

Run from the repository root.

```sh
vendor/transcribe.cpp.sh verify  # pinned source plus patch reproduces the tree
vendor/transcribe.cpp.sh test    # upstream scoring test, no model required
vendor/transcribe.cpp.sh diff    # regenerate only after editing the vendor tree
```

For the optional CPU test, set `PARAKEET_ULTRA_MODEL` to the registry's
`parakeet-ultra-Q8_0.gguf` file. The expected transcripts use eSpeak NG
1.51.1 with the US English voice. The first is the unmodified v0.4.2
transcript. Changing synthesizer or model can change that baseline.

```sh
export PARAKEET_ULTRA_TEST_PCM="$(mktemp)"
espeak-ng -v en-us -s 155 --stdout 'We use post gress Q L and kubernetes at work.' |
  ffmpeg -loglevel error -y -i pipe:0 -ar 16000 -ac 1 -f f32le "$PARAKEET_ULTRA_TEST_PCM"
cargo test -j4 -p delulu-transcribe --test vocabulary -- --ignored
```
