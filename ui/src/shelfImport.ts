import { splitTerms } from "./helpers";

// Preserve spelling and order. The store still validates the whole edit atomically.
export function shelfImport(text: string, existing: string[]) {
  const seen = new Set(existing.map((term) => term.toLowerCase()));
  const terms: string[] = [];
  let duplicates = 0;
  for (const term of splitTerms(text)) {
    const key = term.toLowerCase();
    if (seen.has(key)) duplicates++;
    else {
      terms.push(term);
      seen.add(key);
    }
  }
  return { terms, duplicates };
}
