import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  byteLength,
  currentApproval,
  localCommand,
  maxBytes,
  type Approval,
} from "../dive";
import type { DiveSnapshot } from "../ipc";
import { pearlTarget } from "../pearl/model";
import type { AppState } from "../state";
import { Dive } from "./Dive";

const session: DiveSnapshot = {
  active: true,
  phase: "idle",
  overlay: true,
  level: 0,
  speak: false,
  captions: false,
  transcript: "",
  asked: "",
  reply: "",
  mainReply: "",
  companionReply: "",
  mainApproval: false,
  companionApproval: false,
  card: null,
  error: "",
  busy: false,
  companionBusy: false,
  connecting: false,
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
  expect(html).toMatch(/checked="" value="local"/);
  expect(html).not.toContain("Send to T3");
  expect(html).toContain("Run locally");
  expect(render({ t3: false })).not.toContain("T3 Main");
  expect(render({ active: false, phase: "off" })).toContain("Start Dive");
  expect(render({ phase: "listening" })).toContain("Finish &amp; review");
  expect(render({ phase: "speaking" })).toContain("Stop speaking");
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

test("Main and Companion approvals are bound to message, thread and provider", () => {
  const approval: Approval = {
    target: "main",
    endpoint: session.endpoint,
    thread: null,
    text: "Send this",
  };
  const allowed = (patch: Partial<DiveSnapshot>) =>
    currentApproval(approval, { ...session, ...patch }, approval.text);
  expect(allowed({})).toBe(true);
  for (const patch of [
    { main: "other" },
    { busy: true },
    { active: false },
    { t3: false },
    { endpoint: "changed" },
    { phase: "listening" },
  ] as const) {
    expect(allowed(patch)).toBe(false);
  }
  expect(currentApproval(approval, session, "Updated")).toBe(false);
  const companion = { ...approval, target: "companion" } as const;
  expect(
    currentApproval(companion, { ...session, busy: true }, approval.text),
  ).toBe(true);
  expect(
    currentApproval(
      companion,
      { ...session, companionBusy: true },
      approval.text,
    ),
  ).toBe(false);
  const long = "🌊".repeat(maxBytes / 4 + 1);
  expect(byteLength(long)).toBeGreaterThan(maxBytes);
  expect(currentApproval({ ...approval, text: long }, session, long)).toBe(
    false,
  );
});

test("live replies and cards are escaped text even with concurrent work", () => {
  const html = render({
    busy: true,
    mainReply: "Main result",
    reply: "Local update",
    companionReply: "<script>blocked</script>",
    card: { title: "Local tasks", rows: [{ label: "Waiting", value: "2" }] },
  });
  expect(html).toContain("T3 Main is working");
  expect(html).toContain("Local update");
  expect(html).toContain("Main result");
  expect(render({ busy: true, mainApproval: true })).toContain(
    "T3 Main needs your approval",
  );
  expect(render({ companionBusy: true, companionApproval: true })).toContain(
    "Companion needs your approval",
  );
  expect(html).toContain("&lt;script&gt;blocked&lt;/script&gt;");
  expect(html).toContain("<dt>Waiting</dt><dd>2</dd>");
  expect(html).toContain("Open Tasks");
});

test("only Companion checklists become local controls, at most twelve", () => {
  const one = "- [x] Already done";
  expect(render({ companionReply: one })).toContain(one);
  const list = [
    "Plan",
    one,
    "- [ ] <script>Review</script>",
    ...Array.from({ length: 11 }, (_, i) => `- [ ] Task ${i + 3}`),
    "End",
  ].join("\n");
  expect(render({ mainReply: list })).not.toContain("Companion checklist");
  const html = render({ companionReply: list })
    .split('aria-label="Companion checklist"')[1]
    .split("</div>")[0];
  expect(html.match(/type="checkbox"/g)).toHaveLength(12);
  expect(html.match(/checked=""/g)).toHaveLength(1);
  expect(html).toContain("Plan");
  expect(html).toContain("&lt;script&gt;Review&lt;/script&gt;");
  expect(html).toContain("- [ ] Task 13\nEnd");
});

test("Dive's listening and speaking waves respond to voice in distinct colors", () => {
  const mic = pearlTarget("dive-listening", null);
  const reply = pearlTarget("dive-speaking", null);
  expect(mic.voice).toBe(1);
  expect(reply.voice).toBe(1);
  expect(mic.halo).not.toEqual(reply.halo);
  expect(pearlTarget("dive-thinking", null).rings).toBeGreaterThan(0);
  expect(pearlTarget("dive-idle", null).voice).toBe(0);
});
