import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { byteLength, localCommand, maxBytes } from "../dive";
import type { DiveSnapshot } from "../ipc";
import { pearlTarget } from "../pearl/model";
import type { AppState } from "../state";
import { Dive } from "./Dive";

const session: DiveSnapshot = {
  active: true,
  phase: "idle",
  overlay: true,
  level: 0,
  captions: false,
  transcript: "",
  asked: "",
  reply: "",
  providers: [],
  profile: null,
  continuous: false,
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
  remembered: false,
  restoring: false,
  keyring: true,
  allowAutomatic: false,
  t3: true,
  endpoint: "http://127.0.0.1:5133/mcp",
  main: null,
  companion: null,
};

function render(snapshot: Partial<DiveSnapshot> = {}, draft = "") {
  const state = {
    dive: { snapshot: { ...session, ...snapshot }, draft },
  } as AppState;
  return renderToStaticMarkup(<Dive state={state} />);
}

test("Dive starts local and a transcript cannot directly send to T3", () => {
  const html = render({ transcript: "Check my mail." }, "Check my mail.");
  expect(html).toContain("Check my mail.");
  expect(html).not.toContain("Send to Tasks");
  expect(html).not.toContain("Send to T3");
  expect(html).toContain("Run locally");
  expect(render({ t3: false })).not.toContain("T3 Main");
  expect(render({ active: false, phase: "off" })).toContain("Start Dive");
  expect(render({ phase: "listening" })).toContain("Finish &amp; review");
  expect(html).not.toContain("Speak replies");
  expect(html).toContain("Show replies under the pearl");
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

test("one conversation, no destination selector, explicit live microphone control", () => {
  const choice = { instance: "fixture", model: "voice", options: {} };
  const profile = {
    conversation: choice,
    action: { ...choice, model: "action" },
    automatic: false,
    pauseMs: 1200,
  };
  const html = render({
    profile,
    busy: true,
    mainApproval: true,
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
  expect(html).toContain("Start listening");
  expect(html).toContain("approval in T3");
  expect(html).toContain("&lt;script&gt;blocked&lt;/script&gt;");
  expect(html).toContain("<meter");
  expect(html).not.toMatch(/Open Tasks|Companion|T3 Main|destination/);
  expect(render({ profile, continuous: true, phase: "working" })).toContain(
    "Stop listening",
  );
  expect(render({ profile, overlay: false })).not.toContain("Start listening");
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
