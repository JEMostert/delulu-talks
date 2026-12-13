import type { Engine, ModelStatus } from "./ipc";

export const cohereLanguages = new Set([
  "en",
  "nl",
  "de",
  "fr",
  "es",
  "it",
  "pt",
  "el",
  "pl",
  "zh",
  "ja",
  "ko",
  "vi",
  "ar",
]);

export const speechEngines: { value: Engine; label: string; about: string }[] =
  [
    {
      value: "whisper",
      label: "Whisper",
      about:
        "Runs on your graphics card and follows your language setting and recent context.",
    },
    {
      value: "parakeet",
      label: "Parakeet",
      about:
        "Parakeet Ultra runs on your graphics card or the processor and recognizes 25 European languages automatically. Enabled vocabulary terms help it recognize names and jargon.",
    },
    {
      value: "cohere",
      label: "Cohere",
      about:
        "Cohere detects any of 14 languages or follows one you choose. It skips Smart context. Only text cleanup uses your vocabulary.",
    },
  ];

/** Include the engine outside the picker. Parakeet already names it. */
export function speechName(m: ModelStatus) {
  const match = /^(.*?)\s*\((.*)\)$/.exec(m.label);
  const base = match ? match[1] : m.label;
  const engine = speechEngines.find((e) => e.value === m.engine);
  return {
    name: engine && m.engine !== "parakeet" ? `${engine.label} ${base}` : base,
    tip: match?.[2],
  };
}
