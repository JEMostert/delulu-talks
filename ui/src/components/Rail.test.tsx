import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { Rail } from "./Rail";
import type { RadioState } from "../useRadio";

test("Delulu opens its Talks section on the existing dictation route", () => {
  const html = renderToStaticMarkup(
    <Rail
      page="Dictate"
      status={{
        phase: "idle",
        dataDir: "",
        message: null,
        hotkey: { bound: false, trigger: null, error: null },
        insert: { ready: true, error: null },
        backend: null,
        model: null,
      }}
      radioShown={false}
      radio={{} as RadioState}
      onNavigate={() => {}}
      onStop={() => {}}
      stopping={false}
    />,
  );
  expect(html).toContain("<span>Delulu</span>");
  expect(html).toMatch(
    /aria-current="page"[^>]*><svg.*?<\/svg>Talks<\/button>/,
  );
  expect(html).not.toContain("Delulu Talks");
  expect(html).not.toMatch(/(Assistant|Tasks|Computer)<\/button>/);
  expect(html).toMatch(
    /Talks<\/button>.*?Dive<\/button>.*?Vocabulary<\/button>/,
  );
});
