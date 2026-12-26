import type { DiveChoice, DiveProvider, DiveSnapshot } from "./ipc";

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
    label: prefix === "save draft" ? "Save draft" : "Find action items",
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

/** Connected, with a model. */
export const isReady = (s: DiveSnapshot) => s.t3 && !!s.profile;
/** Recording one message to check before sending. */
export const isRecording = (s: DiveSnapshot) =>
  s.phase === "listening" && !s.continuous;
export const hasChat = (s: DiveSnapshot) =>
  s.messages.length > 0 || !!(s.asked || s.reply || s.card);

export type DiveStep =
  | "launch"
  | "connect"
  | "reconnect"
  | "reconnecting"
  | "signin"
  | "model"
  | "listen"
  | "stop"
  | "finish"
  | "question";

/** The one thing to do next. The primary button always says this. */
export function nextStep(s: DiveSnapshot): DiveStep {
  if (isRecording(s)) return "finish";
  if (s.question) return "question";
  if (s.continuous) return "stop";
  if (s.connecting) return s.restoring ? "reconnecting" : "signin";
  if (!s.t3) return !s.running ? "launch" : s.saved ? "reconnect" : "connect";
  return s.profile ? "listen" : "model";
}

export const micState = (s: DiveSnapshot) =>
  s.paused ? "paused" : s.continuous || s.phase === "listening" ? "on" : "off";

export const emptyChoice: DiveChoice = { instance: "", model: "", options: {} };

export const findModel = (providers: DiveProvider[], choice: DiveChoice) =>
  providers
    .find((p) => p.id === choice.instance)
    ?.models.find((m) => m.id === choice.model);

export const countdown = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
