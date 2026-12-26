import { useCallback, useEffect, useRef, useState } from "react";
import * as ipc from "./ipc";

// The daemon owns progress. Read only on the visible page, without building
// up requests or applying a slow response after an action or disconnection.
export function useSnapshot<T>(read: () => Promise<T>, enabled: boolean) {
  const [snapshot, setSnapshot] = useState<T>();
  const [error, setError] = useState("");
  const generation = useRef(0);

  useEffect(() => {
    if (!enabled) return;
    let timer: ReturnType<typeof setTimeout>;
    let active = true;
    const poll = async () => {
      clearTimeout(timer);
      const token = ++generation.current;
      if (document.hidden) {
        setSnapshot(undefined);
        return;
      }
      try {
        const next = await read();
        if (active && token === generation.current) {
          setSnapshot(next);
          setError("");
        }
      } catch (e) {
        if (active && token === generation.current) {
          setSnapshot(undefined);
          setError(String(e));
        }
      }
      if (active && token === generation.current)
        timer = setTimeout(poll, 1000);
    };
    void poll();
    document.addEventListener("visibilitychange", poll);
    return () => {
      active = false;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [enabled, read]);

  return { snapshot, error, setSnapshot };
}

const list = () => ipc.assistant({ op: "list" });
export function useQueue(stopping: boolean) {
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const { snapshot, error, setSnapshot } = useSnapshot(
    list,
    !busy && !stopping,
  );

  const act = useCallback(
    async (request: ipc.TaskRequest) => {
      setFailure("");
      setBusy(true);
      try {
        const result = await ipc.assistant(request);
        setSnapshot(result);
        return result;
      } catch (e) {
        setFailure(String(e));
      } finally {
        setBusy(false);
      }
    },
    [setSnapshot],
  );
  return {
    queue: snapshot,
    error: error || failure,
    busy: busy || stopping,
    act,
  };
}

export const tasks: Record<ipc.TaskKind, string> = {
  draft: "Save a draft",
  actions: "Find action items",
  editor: "Write in an editor",
  tests: "Run project tests",
  transcribe: "Transcribe audio",
  report: "Save meeting report",
};

export function finished(task: ipc.Task) {
  return ["done", "cancelled", "interrupted", "failed"].includes(task.status);
}
/** Exact shortcut only. Ambiguous names must be chosen by hand and every
 * match still needs review and fresh trust in the selected Cargo project. */
export function workflowShortcut(text: string, saved: ipc.Workflow[]) {
  const phrase = text.trim().match(/^run workflow (.+)$/i)?.[1];
  if (!phrase) return;
  const normalize = (s: string) =>
    s
      .replace(/[.!?]+$/, "")
      .trim()
      .toLowerCase();
  const name = normalize(phrase);
  if (!name) return;
  const matches = saved.filter((w) => normalize(w.name) === name);
  return matches.length === 1 ? matches[0] : undefined;
}

// Never speak task text, paths, or output. Wait for the whole workflow unless
// work has stopped for a handoff, so concurrent jobs get just one reply.
export function spokenUpdate(queue: ipc.Queue, ids: string[]) {
  if (!ids.length) return;
  const submitted = queue.tasks.filter((t) => ids.includes(t.id));
  if (submitted.some((t) => t.canSave))
    return "Editor input is unavailable. You can save the draft in Tasks.";
  if (
    submitted.some((t) => t.status === "failed" || t.status === "interrupted")
  )
    return "A task needs your attention. Open Tasks to review it.";
  if (submitted.length !== ids.length || !submitted.every(finished)) return;
  if (submitted.some((t) => t.status === "cancelled")) return "Task cancelled.";
  return submitted.length > 1
    ? "Your workflow is complete."
    : "Your task is complete.";
}
