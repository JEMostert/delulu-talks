import { expect, test } from "bun:test";
import { shelfImport } from "./shelfImport";

test("preview preserves the first spelling and skips duplicates across both lists", () => {
  expect(
    shelfImport("\uFEFFTauri, T3    Code\r\nGitHub,  t3 Code,  ", ["TAURI"]),
  ).toEqual({
    terms: ["T3 Code", "GitHub"],
    duplicates: 2,
  });
});

test("copied shelves round trip as one term per line", () => {
  const terms = ["C++", "Eén", "T3 Code", "src/main.rs"];
  const text = terms.join("\n");
  expect(shelfImport(text, [])).toEqual({ terms, duplicates: 0 });
  expect(shelfImport(text, terms)).toEqual({ terms: [], duplicates: 4 });
});
