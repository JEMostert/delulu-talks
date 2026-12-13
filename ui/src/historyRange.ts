import type { HistoryPage } from "./ipc";

export type HistoryRange = "today" | "week" | "all";

/** Inclusive local midnight, counting calendar days across daylight saving. */
export function historySince(range: HistoryRange, now = Date.now()) {
  if (range === "all") return null;
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  if (range === "week") start.setDate(start.getDate() - 6);
  return start.getTime();
}

/** Offset paging is only safe while the result set is stable. A new
 * dictation or deletion between requests can move the page boundary. */
export function mergeHistory(
  previous: HistoryPage | undefined,
  next: HistoryPage,
  since: number | null,
): HistoryPage | null {
  if (previous) {
    if (previous.total !== next.total || !next.entries.length) return null;
    const ids = new Set(previous.entries.map((entry) => entry.id));
    if (next.entries.some((entry) => ids.has(entry.id))) return null;
  }

  // Older protocol-1 daemons ignore since. Their newest-first results end
  // at the first out-of-range entry, even on a later page.
  const end =
    since == null
      ? -1
      : next.entries.findIndex((entry) => entry.createdAt < since);
  const added = end < 0 ? next.entries : next.entries.slice(0, end);
  const entries = previous ? previous.entries.concat(added) : added;
  return { entries, total: end < 0 ? next.total : entries.length };
}
