import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { byteLength, localCommand, maxBytes, nextStep } from "../dive";
import type { DiveSnapshot } from "../ipc";
import { pearlTarget } from "../pearl/model";
import type { AppState } from "../state";
import { Dive } from "./Dive";

const choice = { instance: "fixture", model: "voice", options: {} };
const profile = { choice, pauseMs: 1200 };
const session: DiveSnapshot = {
  active: false,
  phase: "off",
  overlay: false,
  level: 0,
  captions: false,
  transcript: "",
  asked: "",
  reply: "",
  providers: [],
  profile,
  continuous: false,
  paused: false,
  messages: [],
  question: false,
  card: null,
  error: "",
  busy: false,
  waiting: 0,
  note: "",
  connecting: false,
  assisted: true,
  approvalSeconds: null,
  code: null,
  running: true,
  saved: true,
  remembered: true,
  restoring: false,
  keyring: true,
  t3: true,
  endpoint: "http://127.0.0.1:5133/mcp",
  thread: null,
};
const live: Partial<DiveSnapshot> = {
  active: true,
  overlay: true,
  phase: "listening",
  continuous: true,
};
const message = { user: true, text: "Open my editor.", card: null };

function render(snapshot: Partial<DiveSnapshot> = {}, dive = {}) {
  const view = { ...session, ...snapshot };
  const state = {
    dive: { snapshot: view, draft: "", error: view.error, ...dive },
  } as unknown as AppState;
  return renderToStaticMarkup(<Dive state={state} />);
}
const step = (snapshot: Partial<DiveSnapshot>) =>
  nextStep({ ...session, ...snapshot });

test("one next step from a closed T3 Code to listening", () => {
  const away = { t3: false, profile: null, saved: false };
  expect(step({ ...away, running: false })).toBe("launch");
  expect(step(away)).toBe("connect");
  expect(step({ ...away, connecting: true })).toBe("signin");
  expect(step({ ...away, connecting: true, restoring: true })).toBe(
    "reconnecting",
  );
  expect(step({ ...away, saved: true })).toBe("reconnect");
  expect(step({ profile: null })).toBe("model");
  // A T3 Code that Delulu cannot detect still works once signed in.
  expect(step({ running: false })).toBe("listen");
  expect(step(live)).toBe("stop");
  expect(step({ ...live, paused: true, phase: "idle" })).toBe("stop");
  expect(step({ ...live, continuous: false })).toBe("finish");
  expect(step({ ...live, question: true })).toBe("question");
});

test("you can type or listen before a session starts", () => {
  const html = render({}, { draft: "Check my mail." });
  expect(html).toContain("Start listening");
  expect(html).toContain("Mic off");
  expect(html).toMatch(/<button class="button primary">Send/);
  expect(html).not.toMatch(/New chat|End Dive|readOnly/i);
});

test("local commands work without T3 Code and free text is never sent", () => {
  const away = { t3: false, profile: null };
  expect(render(away)).not.toContain("<textarea");
  expect(render(away, { draft: "Check my mail." })).toMatch(
    /<button class="button primary" disabled="">Save/,
  );
  expect(render(away, { draft: "save draft Call Alex" })).toMatch(
    /<button class="button primary">Save draft/,
  );
});

test("the microphone and the running job are always visible", () => {
  expect(render(live)).toContain("Mic on");
  expect(render({ ...live, paused: true, phase: "idle" })).toContain(
    "Mic paused",
  );
  const working = render({
    ...live,
    phase: "working",
    busy: true,
    messages: [message],
  });
  expect(working).toContain("Stop listening");
  expect(working).toContain("Stop this job");
  expect(working).toContain("Working on it");
  const queued = render({
    ...live,
    phase: "working",
    busy: true,
    waiting: 3,
    note: "Opening Kleki",
    messages: [message],
  });
  expect(queued).toContain("Opening Kleki");
  expect(queued).toContain("3 waiting");
  expect(queued).toContain("Stop all jobs");
  const asking = render({ ...live, question: true, messages: [message] });
  expect(asking).toContain("Open the question");
  expect(asking).toContain("Stop listening");
  expect(asking).not.toMatch(/approv/i);
});

test("a dismissed error leaves a calm screen", () => {
  const failed: Partial<DiveSnapshot> = {
    active: true,
    phase: "error",
    error: "No answer.",
  };
  expect(render(failed)).toContain("Something went wrong");
  expect(render(failed, { error: "" })).not.toContain("Something went wrong");
});

test("only explicit local commands run and multiline text survives", () => {
  expect(localCommand("status?")?.text).toBe("status");
  expect(localCommand("Save draft A.\nB.")?.text).toBe("save draft A.\nB.");
  expect(localCommand("Action items call Alex.")?.text).toBe(
    "action items call Alex.",
  );
  for (const text of [
    "save draft",
    "action items ",
    "run cargo test",
    "status and send",
    "what is the status?",
  ]) {
    expect(localCommand(text)).toBeUndefined();
  }
});

test("replies are text and cards, never markup", () => {
  const html = render({
    messages: [
      {
        user: false,
        text: "<script>blocked</script>",
        card: {
          title: "Plan",
          text: "",
          rows: [["Time", "2"]],
          bars: [["Done", 3]],
          items: ["Open"],
        },
      },
    ],
  });
  expect(html).toContain("&lt;script&gt;blocked&lt;/script&gt;");
  expect(html).toContain("<meter");
  expect(byteLength("🌊".repeat(maxBytes / 4 + 1))).toBeGreaterThan(maxBytes);
});

test("only Delulu checklists become local controls, at most twelve", () => {
  const one = "- [x] Already done";
  expect(
    render({ messages: [{ user: false, text: one, card: null }] }),
  ).toContain(one);
  const list = [
    "Plan",
    one,
    "- [ ] <script>Review</script>",
    ...Array.from({ length: 11 }, (_, i) => `- [ ] Task ${i + 3}`),
    "End",
  ].join("\n");
  expect(
    render({ messages: [{ user: true, text: list, card: null }] }),
  ).not.toContain("Checklist");
  const html = render({ messages: [{ user: false, text: list, card: null }] })
    .split('aria-label="Checklist"')[1]
    .split("</div>")[0];
  expect(html.match(/type="checkbox"/g)).toHaveLength(12);
  expect(html.match(/checked=""/g)).toHaveLength(1);
  expect(html).toContain("Plan");
  expect(html).toContain("&lt;script&gt;Review&lt;/script&gt;");
  expect(html).toContain("- [ ] Task 13\nEnd");
});

test("Dive's pearl responds to the microphone and rests when idle", () => {
  const mic = pearlTarget("dive-listening", null);
  expect(mic.voice).toBe(1);
  expect(pearlTarget("dive-thinking", null).rings).toBeGreaterThan(0);
  expect(pearlTarget("dive-idle", null).voice).toBe(0);
});
