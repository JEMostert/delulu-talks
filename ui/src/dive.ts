export const maxBytes = 6000;
export const byteLength = (text: string) =>
  new TextEncoder().encode(text).length;

export function localCommand(input: string) {
  const text = input.trim();
  if (/^status[.!?]?$/i.test(text))
    return { label: "Check status", text: "status" };
  const match = /^(save draft|action items)\s+([\s\S]+)$/i.exec(text);
  if (!match) return;
  const prefix = match[1].toLowerCase();
  return {
    label: "Run locally",
    text: prefix + " " + match[2],
  };
}

// Only recognize standalone Markdown task lines. Keep surrounding text and
// any excess items verbatim. Never interpret links, HTML, or other markup.
export function checklist(text: string) {
  const parts: { text: string; checked?: boolean }[] = [];
  const lines = text.split(/\r?\n/);
  let start = 0;
  let count = 0;
  for (let i = 0; i < lines.length && count < 12; i++) {
    const item = /^\s*[-*+]\s+\[([ xX])\]\s+(\S.*)$/.exec(lines[i]);
    if (!item) continue;
    if (i > start) parts.push({ text: lines.slice(start, i).join("\n") });
    parts.push({ text: item[2], checked: item[1] !== " " });
    start = i + 1;
    count++;
  }
  if (count < 2) return;
  if (start < lines.length) parts.push({ text: lines.slice(start).join("\n") });
  return parts;
}
