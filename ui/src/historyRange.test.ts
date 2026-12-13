import { expect, test } from "bun:test";
import { mergeHistory, historySince } from "./historyRange";
import type { HistoryEntry } from "./ipc";

const entry = (id: string): HistoryEntry => ({
  id,
  createdAt: 0,
  text: "",
  language: "en",
  model: "m",
  audioMs: 0,
  sttMs: 0,
  totalMs: 0,
});

test("ranges start at local midnight including six previous calendar days", () => {
  const now = new Date(2026, 2, 30, 0, 30).getTime();
  expect(historySince("today", now)).toBe(new Date(2026, 2, 30).getTime());
  expect(historySince("week", now)).toBe(new Date(2026, 2, 24).getTime());
  expect(historySince("all", now)).toBeNull();
});

test("append in order and restart when the result set moved", () => {
  const first = { entries: [entry("a")], total: 2 };
  const last = { entries: [entry("b")], total: 2 };
  expect(mergeHistory(first, last, null)).toEqual({
    entries: [entry("a"), entry("b")],
    total: 2,
  });
  expect(mergeHistory(first, first, null)).toBeNull();
  expect(mergeHistory(first, { ...last, total: 3 }, null)).toBeNull();
  expect(mergeHistory(first, { ...last, entries: [] }, null)).toBeNull();
});

test("an older daemon that ignores since stops at the range boundary", () => {
  const first = { entries: [{ ...entry("a"), createdAt: 2 }], total: 40 };
  const next = {
    entries: [{ ...entry("b"), createdAt: 1 }, entry("c")],
    total: 40,
  };
  expect(mergeHistory(first, next, 1)).toEqual({
    entries: [first.entries[0], next.entries[0]],
    total: 2,
  });
  expect(mergeHistory(first, next, 2)).toEqual({
    entries: first.entries,
    total: 1,
  });
  expect(mergeHistory(undefined, next, 2)).toEqual({ entries: [], total: 0 });
});
