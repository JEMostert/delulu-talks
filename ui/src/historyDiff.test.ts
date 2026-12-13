import { expect, test } from "bun:test";
import { historyDiff } from "./historyDiff";

test("diff separates changed words and punctuation from context", () => {
  expect(historyDiff("Meet at ten.", "Meet at eleven!")).toEqual([
    { kind: "same", text: "Meet at " },
    { kind: "removed", text: "ten." },
    { kind: "added", text: "eleven!" },
  ]);
  expect(historyDiff("well well", "well")).toEqual([
    { kind: "same", text: "well" },
    { kind: "removed", text: " well" },
  ]);
});

test("changes round-trip both transcripts exactly, including whitespace and Unicode", () => {
  for (const [raw, cleaned] of [
    ["", "Start"],
    ["Um", ""],
    ["same", "same"],
    ["Um, hello\nhello…", "Hello, hello!"],
    ["Één ☕️  graag", "Eén ☕️ graag."],
    ["今天天气不错", "今天的天气不错！"],
    ["👩🏽‍💻 developer", "👩🏽‍💻 senior developer"],
    ["   a ", "  a\n"],
  ]) {
    const changes = historyDiff(raw, cleaned);
    expect(
      changes
        .filter((c) => c.kind !== "added")
        .map((c) => c.text)
        .join(""),
    ).toBe(raw);
    expect(
      changes
        .filter((c) => c.kind !== "removed")
        .map((c) => c.text)
        .join(""),
    ).toBe(cleaned);
  }
});

test("large rewrites have a bounded fallback and retain common ends", () => {
  const before = "one ".repeat(2000);
  const after = "two ".repeat(2000);
  const diff = historyDiff("Start " + before + "end", "Start " + after + "end");
  expect(diff.map((part) => part.kind)).toEqual([
    "same",
    "removed",
    "added",
    "same",
  ]);
  expect(diff[1].text).toBe(before.trimEnd());
  expect(diff[2].text).toBe(after.trimEnd());
});
