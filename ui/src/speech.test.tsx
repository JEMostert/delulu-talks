import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { ModelControl } from "./components/ModelControl";
import type { Language, ModelStatus, Settings, Status } from "./ipc";
import { invoke } from "./mock";
import { Dictate } from "./screens/Dictate";
import { Models } from "./screens/Models";
import { useAppState } from "./state";

const defaults = await invoke<Settings>("get_settings");
const status = await invoke<Status>("get_status");
const languages = await invoke<Language[]>("list_languages");
const catalogue = await invoke<ModelStatus[]>("list_models");
const legacy = catalogue.filter((m) => m.engine !== "cohere");
const [nano, full] = catalogue.filter((m) => m.engine === "cohere");

function renderSpeech(
  selectedModel: ModelStatus,
  models = catalogue,
  language = "auto",
) {
  const settings = { ...defaults, model: selectedModel.id, language };
  function Fixture({ page }: { page: "setup" | "dictate" | "models" }) {
    const base = useAppState();
    const modelProps = {
      ...base.modelProps,
      settings,
      models,
      selectedModel,
      modelReady: selectedModel.downloaded,
    };
    const state = { ...base, status, settings, models, languages, modelProps };
    if (page === "setup") return <ModelControl {...modelProps} />;
    if (page === "models") return <Models state={state} />;
    return <Dictate state={state} />;
  }
  return {
    setup: renderToStaticMarkup(<Fixture page="setup" />),
    dictate: renderToStaticMarkup(<Fixture page="dictate" />),
    models: renderToStaticMarkup(<Fixture page="models" />),
    settings,
  };
}

test("Whisper stays selected and older catalogues offer no Cohere controls", () => {
  const initial = legacy.find((m) => m.id === defaults.model)!;
  expect(initial.engine).toBe("whisper");
  const { setup, dictate, models } = renderSpeech(initial, legacy);
  for (const html of [setup, dictate, models])
    expect(html).not.toContain("Cohere");
  expect(dictate).toContain("Your languages");
  expect(dictate).toContain('id="dictate-context"');
});

test("setup, Dictate and Models use the variants in the catalogue", () => {
  for (const [model, size] of [
    [nano, "528 MB"],
    [full, "2352 MB"],
  ] as const) {
    const { setup, dictate, models } = renderSpeech(model);
    for (const html of [setup, dictate]) {
      expect(html).toContain('value="cohere"');
      expect(html).toContain('value="cohere-transcribe-2.0-nano-q8_0"');
      expect(html).toContain('value="cohere-transcribe-2.0-q8_0"');
      expect(html).toContain("Apache 2.0");
      expect(html).toContain(size);
    }
    expect(models).toContain(
      `Download Cohere ${model.label} (Apache 2.0 licence)`,
    );
    expect(models).toContain("For Dutch and mixed text");
    expect(models).toContain("Compact · 14 languages");
    const single = renderSpeech(model, [...legacy, model]);
    for (const html of [single.setup, single.dictate]) {
      expect(html).not.toContain('id="model"');
      expect(html).toContain(model.label);
    }
  }
});

test("Cohere offers automatic detection or one of 14 languages without changing saved preferences", () => {
  const { dictate, settings } = renderSpeech(nano, catalogue, "is");
  const select =
    dictate.match(/<select id="dictate-language".*?<\/select>/)?.[0] ?? "";
  expect(
    [...select.matchAll(/value="(.*?)"/g)].map((m) => m[1]).sort(),
  ).toEqual("auto en nl de fr es it pt el pl zh ja ko vi ar".split(" ").sort());
  expect(select).toContain('value="auto" selected=""');
  expect(dictate).toContain("Icelandic is saved");
  expect(settings.language).toBe("is");
  expect(settings.smartContext).toBe(true);
  expect(settings.allowedLanguages).toEqual(["nl", "en"]);
  const automatic = renderSpeech(full).dictate;
  expect(automatic).not.toContain("Your languages");
  expect(automatic).not.toContain('id="dictate-context"');
  expect(automatic).toContain("Only text cleanup uses your vocabulary");
  expect(renderSpeech(full, catalogue, "nl").dictate).toContain(
    'value="nl" selected=""',
  );
});
