import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { mockIPC } from "@tauri-apps/api/mocks";
import * as ipc from "./ipc";
import { TaskRow } from "./screens/Tasks";
import { WindowSummary } from "./screens/Computer";
import { finished, spokenUpdate, workflowShortcut } from "./work";

const task: ipc.Task = {
  id: "6fef122a-21e1-4d6f-9249-34d134c1ed52",
  created: 0,
  title: "Run project tests",
  kind: "tests",
  status: "running",
  resource: "cargo:/private/project",
  progress: 10,
  result: "",
  depends: ["prerequisite-id"],
  detail: "Running tests",
  canSave: false,
  canPause: false,
  stopping: false,
  truncated: false,
};

const queue = (...tasks: ipc.Task[]): ipc.Queue => ({
  tasks,
  workers: 2,
  capacity: 16,
  waiting: 0,
  submitted: [],
  workflows: [],
  stopGeneration: 0,
});
const row = (changes: Partial<ipc.Task> = {}) =>
  renderToStaticMarkup(
    <TaskRow
      task={{ ...task, ...changes }}
      busy={false}
      act={async () => undefined}
      copy={() => {}}
    />,
  );

test("running work shows the owner, dependencies and allowed actions", () => {
  const html = row();
  expect(html).toContain("6fef122a owns cargo:/private/project");
  expect(html).toContain("prerequisite-id");
  expect(html).toContain('aria-valuenow="10"');
  expect(html).toContain("Cancel");
  expect(html).not.toContain("Pause");
  expect(row({ kind: "transcribe", canPause: true })).toContain("Pause");
  expect(row({ status: "paused" })).toContain("Resume");
});

test("only an authorized editor handoff offers the file fallback", () => {
  const editor = { ...task, kind: "editor", status: "blocked" } as const;
  expect(row(editor)).not.toContain("Save as file");
  expect(row({ ...editor, canSave: true })).toContain("Save as file");
  expect(finished(editor)).toBe(false);
  expect(finished({ ...task, status: "interrupted" })).toBe(true);
  expect(row({ status: "interrupted" })).not.toContain("Resume");
});

test("history escapes output and identifies truncated results before copying", () => {
  const html = row({
    status: "done",
    result: "<script>note</script>",
    truncated: true,
    detail: "Verified",
  });
  expect(html).toContain("Verified");
  expect(html).toContain("&lt;script&gt;note");
  expect(html).toContain("Copy visible excerpt");
  expect(html).toContain("Show full result");
  expect(html).not.toContain("Cancel");
});

test("spoken replies wait for all submitted jobs and only speak status", () => {
  const done = { ...task, status: "done", result: "Personal text" } as const;
  const next = { ...task, id: "next" };
  const ids = [task.id, next.id];
  expect(spokenUpdate(queue(done), ids)).toBeUndefined();
  expect(spokenUpdate(queue(done, next), ids)).toBeUndefined();
  expect(spokenUpdate(queue(done, { ...next, status: "done" }), ids)).toBe(
    "Your workflow is complete.",
  );
  expect(
    spokenUpdate(queue(done, { ...next, status: "failed" }), ids),
  ).toContain("attention");
  expect(
    spokenUpdate(
      queue({ ...next, status: "blocked", kind: "editor", canSave: true }),
      [next.id],
    ),
  ).toContain("save the draft");
  expect(spokenUpdate(queue(done), [])).toBeUndefined();
});

test("voice shortcuts match one whole saved name, never a partial or ambiguous command", () => {
  const saved = {
    name: "Monday sync",
    audio: "/path.wav",
    project: "/project",
  };
  for (const text of [
    "Run workflow MONDAY SYNC",
    "run workflow Monday sync.",
    " Run workflow Monday sync! ",
  ]) {
    expect(workflowShortcut(text, [saved])).toBe(saved);
  }
  for (const text of [
    "Monday sync",
    "Run workflow Monday",
    "Run workflow Monday sync; whoami",
    "Run workflow Monday sync\nextra",
  ]) {
    expect(workflowShortcut(text, [saved])).toBeUndefined();
  }
  expect(
    workflowShortcut("Run workflow Monday sync.", [
      saved,
      { ...saved, name: "MONDAY SYNC." },
    ]),
  ).toBeUndefined();
});

test("a window row distinguishes unknown protocol and never exposes the capture token", () => {
  const win: ipc.DesktopWindow = {
    id: "9017199254740995",
    token: "private-token",
    title: "Editor",
    app_id: null,
    pid: null,
    workspace_id: null,
    focused: false,
    width: 300,
    height: 200,
    protocol: "unknown",
  };
  const render = (protocol: ipc.DesktopWindow["protocol"]) =>
    renderToStaticMarkup(<WindowSummary win={{ ...win, protocol }} />);
  expect(render("unknown")).toContain("Unknown · #9017199254740995");
  expect(render("wayland")).toContain("Wayland");
  expect(render("xwayland")).toContain("XWayland");
  expect(render("wayland")).not.toContain("private-token");
});

test("Assistant voice and capture commands stay separate from dictation", async () => {
  const calls: unknown[] = [];
  Object.assign(globalThis, { window: {} });
  try {
    mockIPC((cmd, args) => {
      calls.push([cmd, args]);
    });
    await ipc.assistantVoice("start");
    await ipc.assistantVoice("cancel");
    await ipc.computer(17);
    await ipc.captureWindow("selected-token");
    await ipc.taskResult("task-id");
    expect(calls).toEqual([
      ["assistant_voice", { action: "start" }],
      ["assistant_voice", { action: "cancel" }],
      ["assistant", { request: { op: "computer", stopGeneration: 17 } }],
      ["assistant", { request: { op: "capture", token: "selected-token" } }],
      ["assistant", { request: { op: "result", id: "task-id" } }],
    ]);
  } finally {
    Reflect.deleteProperty(globalThis, "window");
  }
});
