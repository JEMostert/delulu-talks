import { useCallback, useEffect, useRef, useState } from "react";
import * as ipc from "./ipc";
import type { Page } from "./state";

// Keep review text in memory across page changes. Nothing in this hook sends
// a transcript. Only a specific button in the Dive composer can do that.
export function useDive(
  visible: boolean,
  navigate: (page: Page) => void,
  stopVersion: number,
) {
  const [snapshot, setSnapshot] = useState<ipc.DiveSnapshot>();
  const [draft, setDraft] = useState("");
  const [pending, setPending] = useState<ipc.DiveRequest["op"]>();
  const [failure, setFailure] = useState("");
  const [offline, setOffline] = useState("");
  const [revision, refresh] = useState(0);
  const transcript = useRef("");
  const generation = useRef(0);
  const acting = useRef(false);

  const update = useCallback((next: ipc.DiveSnapshot) => {
    // Most polls are identical. Spare the shell and the active form a render.
    setSnapshot((prev) =>
      prev && JSON.stringify(prev) === JSON.stringify(next) ? prev : next,
    );
    if (!next.active) setDraft("");
    else if (next.transcript && next.transcript !== transcript.current) {
      setDraft((text) =>
        [text.trimEnd(), next.transcript].filter(Boolean).join("\n"),
      );
    }
    transcript.current = next.transcript;
    setOffline("");
  }, []);

  useEffect(() => {
    let active = true;
    const unlisten = [
      ipc.onDiveChanged(() => active && refresh((v) => v + 1)),
      ipc.onDiveReview(() => {
        if (active && !document.hidden) navigate("Dive");
      }),
    ];
    return () => {
      active = false;
      for (const off of unlisten) void off.then((fn) => fn()).catch(() => {});
    };
  }, [navigate]);

  // Read once for the rail, then rely on start/end events on other pages.
  // Never apply a stale status response across a command or a global stop.
  useEffect(() => {
    if (pending) return;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      clearTimeout(timer);
      const token = ++generation.current;
      if (document.hidden || acting.current) return;
      try {
        const next = await ipc.dive({ op: "status" });
        if (token === generation.current) update(next);
      } catch (error) {
        if (token === generation.current) setOffline(String(error));
      }
      if (visible && token === generation.current)
        timer = setTimeout(poll, 350);
    }
    void poll();
    document.addEventListener("visibilitychange", poll);
    return () => {
      ++generation.current;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [visible, pending, revision, stopVersion, update]);

  const act = useCallback(
    async (request: ipc.DiveRequest) => {
      if (acting.current) return;
      acting.current = true;
      ++generation.current;
      setPending(request.op);
      setFailure("");
      try {
        const next = await ipc.dive(request);
        update(next);
        if (request.op === "send" && !next.error) setDraft("");
        return next;
      } catch (e) {
        setFailure(String(e));
      } finally {
        acting.current = false;
        setPending(undefined);
        // Immediate IPC replies may batch both pending updates in one render.
        refresh((v) => v + 1);
      }
    },
    [update],
  );

  // Without a desktop pearl, this page is the only microphone indicator.
  // Leaving it must stop the recording, even when Start raced navigation.
  const inWindow = snapshot?.phase === "listening" && !snapshot.overlay;
  const cancelled = useRef(false);
  useEffect(() => {
    if (!inWindow) {
      cancelled.current = false;
      return;
    }
    if (pending) return;
    let active = true;
    function cancel() {
      if (!active || cancelled.current || acting.current) return;
      cancelled.current = true;
      void act({ op: "cancel" });
    }
    if (!visible || document.hidden) {
      cancel();
      return;
    }
    const hide = () => {
      if (document.hidden) cancel();
    };
    document.addEventListener("visibilitychange", hide);
    const off = ipc.onVoiceHidden(cancel).catch(() => undefined);
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", hide);
      void off.then((fn) => fn?.());
    };
  }, [inWindow, pending, visible, act]);

  return {
    snapshot,
    draft,
    setDraft,
    act,
    pending,
    offline,
    error: offline || failure || snapshot?.error,
  };
}
