import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  byteLength,
  emptyChoice,
  localCommand,
  maxBytes,
  nextStep,
  pickModel,
} from "../dive";
import type { DiveProvider, DiveSnapshot } from "../ipc";
import { pearlTarget } from "../pearl/model";
import type { AppState } from "../state";
import { Dive } from "./Dive";

const choice = { instance: "fixture", model: "voice", options: {} };
const profile = {
  conversation: choice,
  action: { ...choice, model: "action" },
  pauseMs: 1200,
};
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
  mainApproval: false,
  companionApproval: false,
  card: null,
  error: "",
  busy: false,
  companionBusy: false,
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
  main: null,
  companion: null,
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
  expect(step({ profile: null })).toBe("models");
  // A T3 Code that Delulu cannot detect still works once signed in.
  expect(step({ running: false })).toBe("listen");
  expect(step(live)).toBe("stop");
  expect(step({ ...live, paused: true, phase: "idle" })).toBe("stop");
  expect(step({ ...live, continuous: false })).toBe("finish");
  expect(step({ ...live, companionApproval: true })).toBe("question");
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
  const asking = render({ ...live, mainApproval: true, messages: [message] });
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

test("the first model fills the other role and never replaces a choice", () => {
  const effort = { id: "effort", values: ["low", "high"], default: null };
  const providers: DiveProvider[] = [
    {
      id: "p",
      name: "P",
      models: [
        { id: "a", label: "A", effort },
        { id: "b", label: "B", effort: null },
      ],
    },
  ];
  const empty = {
    conversation: emptyChoice,
    action: emptyChoice,
    pauseMs: 1200,
  };
  const a = { instance: "p", model: "a" };
  const both = pickModel(empty, "action", a, providers);
  expect(both.action.options).toEqual({});
  expect(both.conversation).toEqual({ ...a, options: { effort: "low" } });
  const next = pickModel(
    both,
    "conversation",
    { instance: "p", model: "b" },
    providers,
  );
  expect(next.conversation).toEqual({
    instance: "p",
    model: "b",
    options: {},
  });
  expect(next.action).toEqual(both.action);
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

test("Kleki frames appear in the conversation only while supplied", () => {
  const messages = [{ user: true, text: "Draw a cat", card: null }];
  const active = render({ messages, drawing: "iVBORw0KGgo=" });
  expect(active).toContain("Kleki · Separate canvas");
  expect(active).toContain("data:image/png;base64,iVBORw0KGgo=");
  expect(render({ messages, drawing: null })).not.toContain(
    "Kleki · Separate canvas",
  );
});
