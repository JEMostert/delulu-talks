export type Change = { kind: "same" | "removed" | "added"; text: string };

const segmenter = new Intl.Segmenter(undefined, { granularity: "word" });
const tokens = (text: string) =>
  Array.from(segmenter.segment(text), (part) => part.segment);

/** Keep punctuation, spacing and case so either original string can be
 * reconstructed. Prefer matching words over incidental spaces. */
export function historyDiff(raw: string, cleaned: string): Change[] {
  const before = tokens(raw);
  const after = tokens(cleaned);
  let start = 0;
  let end = before.length;
  let stop = after.length;
  while (start < end && before[start] === after[start]) start++;
  while (end > start && stop > start && before[end - 1] === after[stop - 1]) {
    end--;
    stop--;
  }

  const changes: Change[] = [];
  function push(kind: Change["kind"], text: string) {
    if (!text) return;
    const last = changes.at(-1);
    if (last?.kind === kind) last.text += text;
    else changes.push({ kind, text });
  }
  push("same", before.slice(0, start).join(""));
  const rows = end - start;
  const cols = stop - start;
  // Bound the longest-common-subsequence table to 2 MiB. On a very long
  // rewrite keep both sides of the changed span, including all its words.
  if (!rows || !cols || (rows + 1) * (cols + 1) > 524288) {
    push("removed", before.slice(start, end).join(""));
    push("added", after.slice(start, stop).join(""));
  } else {
    const score = new Uint32Array((rows + 1) * (cols + 1));
    const at = (i: number, j: number) => (i - start) * (cols + 1) + j - start;
    for (let i = end - 1; i >= start; i--) {
      const weight = before[i].trim() ? 4 : 1;
      for (let j = stop - 1; j >= start; j--) {
        score[at(i, j)] =
          before[i] === after[j]
            ? weight + score[at(i + 1, j + 1)]
            : Math.max(score[at(i + 1, j)], score[at(i, j + 1)]);
      }
    }
    let i = start;
    let j = start;
    while (i < end || j < stop) {
      if (i < end && j < stop && before[i] === after[j]) {
        push("same", before[i++]);
        j++;
      } else if (
        j === stop ||
        (i < end && score[at(i + 1, j)] >= score[at(i, j + 1)])
      ) {
        push("removed", before[i++]);
      } else {
        push("added", after[j++]);
      }
    }
  }
  push("same", before.slice(end).join(""));
  return changes;
}
