# Choose a speech engine

Pick an engine in **Dictate**. Switch between installed models without a restart or download another in **Models**. Existing choices stay in place when you update.

- **Whisper** (Large v3 Turbo by default, or Small) can limit automatic detection to a short list of languages. It uses vocabulary and recent dictation as hints with Smart context on.
- **Parakeet Ultra** is a fast choice for 25 European languages. It detects the language itself. Enabled shelves give it [phrase hints](../crates/transcribe/README.md) for up to 100 terms within 1,500 characters, even with cleanup and Smart context off.
- **Cohere Transcribe 2** (2.35 GB) is our pick for Dutch and mixed technical dictation on the [benchmark recordings](benchmarks/dictation/cohere.md). **Transcribe 2 Nano** (528 MB) is the smaller alternative. Both run locally. Neither reads Smart context or vocabulary during recognition. Text cleanup can still use your vocabulary.

Cohere accepts a fixed language or detects any of 14 languages automatically. These are Arabic, Chinese, Dutch, English, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish and Vietnamese. A saved language outside that set switches to automatic for Cohere and stays saved for other engines. The app estimates the language label for automatic transcripts from the text, which can be unreliable for short phrases.

Your own microphone, room, accent and names may change the result. Try the same short script with each model.

## The script (about 10 minutes)

Use the microphone you dictate with, in your normal room. For each item, write down what you meant to say; for the free items, type it right after.

1. **Short replies, 2 minutes (16 items, 1–3 s each).** 8 Dutch and 8 English, the way you answer an agent: "Ja, doe maar.", "Nee, laat staan.", "Oké, push hem.", "Yes, merge it.", "Looks good to me.", "Wacht even.", "Stop.", "Try again."
2. **Normal dictation, 3 minutes (12 items, 8–15 s).** 4 Dutch, 4 English and 4 mixed, about what you are working on, with names from your vocabulary: "Kun je in T3 Code de Tauri build fixen, want Cargo geeft een linker error op Wayland."
3. **Mixed with names, 2 minutes (8 items).** Deliberately many names per sentence, in both orders: Dutch with English names, and English with Dutch words.
4. **Long, 2 minutes (2 items, 40–60 s each).** One Dutch, one English, the way you would explain a bug to an agent, pauses included.
5. **Non-speech and switching, 1 minute.**
   - 4 items: hold still for 3 s; breathe; type on the keyboard; click the mouse. Nothing should be typed.
   - The switch test, with smart context on: say an English sentence, then its Dutch version, as two separate dictations. Both should come out in the language you spoke.

## Compare them in the app

1. On the **Dictate** page, pick **Whisper** and dictate the script into a text window. Cleanup can stay on: what gets typed is what matters.
2. Repeat with **Parakeet** and **Cohere**. For Cohere, use the model menu to compare Nano and the full model.
3. Open the history on **Dictate**. Each entry keeps the typed text and, with cleanup on, the raw transcript (the toggle on the entry). Expand an entry to see the speech model, timings and word changes. Compare item by item: words wrong or missing, names spelled right, anything typed for the non-speech items, the long items complete, and the switch test in the right language.

## Compare the same recordings (more exact)

For an exact comparison, record each item once and give every model the same file.

```sh
arecord -f S16_LE -r 16000 -c 1 short-01.wav    # one file per item, Ctrl+C to stop
```

Then, with a release engine built (`bun run build:engine`):

```sh
export DELULU_ENGINE=$PWD/target/release/delulu-engine
for model in large-v3-turbo-q5_0 small parakeet-ultra-q8_0 \
  cohere-transcribe-2.0-q8_0 cohere-transcribe-2.0-nano-q8_0
do
  cargo run --release -p delulu-dictation --example bench -- "$model" *.wav
done
```

Each line shows the file, the language, the time from the end of the audio to the text, and the text. The engines run exactly as the app runs them, without your vocabulary prompt; `DELULU_ALLOWED=nl,en` (the default) is the language set Whisper chooses from.

To compare Parakeet with and without phrase hints, repeat its command with `DELULU_PARAKEET_SHELF=/path/to/terms.txt` set. Use one term per line. For a repeatable comparison with timing percentiles, word error rates and silence checks, see the [local dictation benchmark](benchmarks/dictation/README.md).

Keep the recordings private: they hold your voice and your work. Do not commit them.
