import type { DiveRequest, DiveSnapshot } from "./ipc";

// Dive for the browser build. ?dive= picks where it starts: off, closed,
// connect, waiting, replaced, models, ready, recording, listening, working,
// chat, paused, question or error. From there the buttons work.
const effort = {
  id: "effort",
  values: ["low", "medium", "high"],
  default: "medium",
};
const providers: DiveSnapshot["providers"] = [
  {
    id: "north",
    name: "North",
    models: [
      { id: "swift", label: "Sample Swift", effort },
      { id: "deep", label: "Sample Deep", effort },
    ],
  },
  {
    id: "south",
    name: "South",
    models: [{ id: "tide", label: "Sample Tide", effort: null }],
  },
];
const profile = {
  conversation: {
    instance: "north",
    model: "swift",
    options: { effort: "low" },
  },
  action: { instance: "north", model: "deep", options: {} },
  pauseMs: 1200,
};
const endpoint = "http://127.0.0.1:5133/mcp";
const base: DiveSnapshot = {
  active: false,
  phase: "off",
  level: 0,
  overlay: false,
  captions: true,
  transcript: "",
  reply: "",
  error: "",
  t3: true,
  connecting: false,
  assisted: true,
  approvalSeconds: null,
  code: null,
  running: true,
  saved: true,
  remembered: true,
  restoring: false,
  keyring: true,
  endpoint,
  main: null,
  companion: null,
  busy: false,
  asked: "",
  companionBusy: false,
  continuous: false,
  paused: false,
  providers,
  profile,
  messages: [],
  mainApproval: false,
  companionApproval: false,
  card: null,
};
const away: Partial<DiveSnapshot> = {
  t3: false,
  saved: false,
  remembered: false,
  providers: [],
  profile: null,
};
const open: Partial<DiveSnapshot> = {
  active: true,
  overlay: true,
  phase: "idle",
};
const live: Partial<DiveSnapshot> = {
  ...open,
  phase: "listening",
  continuous: true,
};
const chat: DiveSnapshot["messages"] = [
  { user: true, text: "What’s left before the release?", card: null },
  {
    user: false,
    text: "Two things. The notes need a last look and the build is still running.",
    card: {
      title: "Release",
      text: "",
      items: [],
      rows: [
        ["Tests", "Passed"],
        ["Notes", "Draft"],
        ["Build", "Running"],
      ],
      bars: [
        ["Done", 5],
        ["To do", 2],
      ],
    },
  },
  { user: true, text: "Give me a checklist for that.", card: null },
  {
    user: false,
    text: "Here you go.\n- [x] Run the tests\n- [ ] Read the notes once more\n- [ ] Check the build",
    card: null,
  },
];
const job: DiveSnapshot["messages"] = [
  ...chat,
  { user: true, text: "Open the release notes in my editor.", card: null },
];
const waiting: Partial<DiveSnapshot> = {
  ...away,
  connecting: true,
  code: "copied",
  approvalSeconds: 287,
};
const states: Record<string, Partial<DiveSnapshot>> = {
  off: {},
  closed: { ...away, running: false, saved: true, assisted: false },
  connect: away,
  waiting,
  replaced: { ...waiting, code: "replaced", approvalSeconds: 194 },
  models: { profile: null },
  ready: open,
  recording: { ...open, phase: "listening" },
  listening: live,
  working: { ...live, phase: "working", busy: true, messages: job },
  chat: { ...live, messages: chat },
  paused: { ...live, paused: true, messages: chat },
  question: {
    ...live,
    phase: "attention",
    busy: true,
    mainApproval: true,
    messages: job,
  },
  error: {
    ...open,
    phase: "error",
    error: "T3 Code did not answer. Check T3 before retrying.",
    messages: job,
  },
};

let view: DiveSnapshot | undefined;
let expires: number | undefined;
let work: ReturnType<typeof setTimeout> | undefined;

export function mockDive(
  request: DiveRequest,
  start: string | null,
  changed: () => void,
): DiveSnapshot {
  const now = (view ??= structuredClone({
    ...base,
    ...(states[start ?? "off"] ?? {}),
  }));
  const set = (patch: Partial<DiveSnapshot>) => Object.assign(now, patch);
  const later = (ms: number, patch: () => Partial<DiveSnapshot>) => {
    clearTimeout(work);
    work = setTimeout(() => {
      set(patch());
      changed();
    }, ms);
  };
  const rest = () => (now.continuous ? "listening" : "idle");
  if (request.op !== "status" && request.op !== "options") set({ error: "" });
  switch (request.op) {
    case "start":
      set(open);
      break;
    case "end":
      clearTimeout(work);
      set({
        active: false,
        overlay: false,
        phase: "off",
        continuous: false,
        paused: false,
        busy: false,
        companionBusy: false,
        mainApproval: false,
        messages: [],
        transcript: "",
        asked: "",
        reply: "",
        card: null,
      });
      break;
    case "continuous":
      set(live);
      break;
    case "listen":
      set({ ...open, phase: "listening", transcript: "" });
      break;
    case "finish":
      set({
        phase: "attention",
        transcript: "Move lunch with Alex to one o’clock.",
      });
      break;
    case "cancel":
      set({ continuous: false, paused: false });
      if (!now.busy && !now.companionBusy) set({ phase: "idle" });
      break;
    case "halt":
      clearTimeout(work);
      set({ busy: false, mainApproval: false, phase: rest() });
      break;
    case "review":
    case "reopen":
      break;
    case "forget":
      set({ messages: [], asked: "", reply: "", card: null });
      break;
    case "disconnect":
      clearTimeout(work);
      set({ ...away, connecting: false, code: null, approvalSeconds: null });
      break;
    case "launch":
      if (!now.running)
        later(2000, () => ({
          running: true,
          assisted: true,
          ...(now.saved ? { t3: true, providers, profile } : {}),
        }));
      break;
    case "retry":
      set({ t3: true, providers, profile });
      break;
    case "connect":
      set({
        connecting: true,
        approvalSeconds: 300,
        code: request.assisted ? "copied" : null,
      });
      later(6000, () => ({
        t3: true,
        saved: request.remember,
        remembered: request.remember,
        connecting: false,
        approvalSeconds: null,
        code: null,
        providers,
      }));
      break;
    case "recopy":
      set({ code: "copied" });
      break;
    case "options":
      set({ captions: request.captions });
      break;
    case "configure":
      set({ profile: request.profile, messages: [] });
      break;
    case "check":
    case "send": {
      if (!now.active) set(open);
      set({ transcript: "" });
      if (request.op !== "send" || request.local) {
        set({
          phase: "done",
          asked: request.op === "send" ? request.text : "status",
          reply: "You have 2 tasks running.",
          card: {
            title: "Local tasks",
            rows: [
              { label: "Running", value: "2" },
              { label: "Waiting", value: "3 of 16" },
            ],
          },
        });
        break;
      }
      set({
        phase: "thinking",
        companionBusy: true,
        messages: [
          ...now.messages,
          { user: true, text: request.text, card: null },
        ],
      });
      later(1500, () => ({
        phase: rest(),
        companionBusy: false,
        messages: [
          ...now.messages,
          { user: false, text: "Sure. Here’s what I found.", card: null },
        ],
      }));
      break;
    }
  }
  if (now.approvalSeconds != null) {
    expires ??= Date.now() + now.approvalSeconds * 1000;
    const left = Math.max(0, Math.round((expires - Date.now()) / 1000));
    set({ approvalSeconds: left });
  } else expires = undefined;
  if (now.phase === "listening" && !now.paused)
    set({ level: 0.35 + 0.3 * Math.sin(Date.now() / 260) });
  else set({ level: 0 });
  return structuredClone(now);
}
