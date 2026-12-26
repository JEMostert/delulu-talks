import { useEffect, useState } from "react";
import { meterLevel } from "./helpers";
import * as ipc from "./ipc";
import type { Page } from "./state";

// Outside first run, step stays at zero. Device enumeration is only needed
// when the microphone picker is actually on screen.
export function showsMicrophone(
  page: Page,
  phase: ipc.Phase | undefined,
  step: number,
) {
  return phase === "needsSetup" ? step === 0 : page === "Dictate";
}

// Tauri may finish registering a listener after navigation or a short recording.
export function watchLevel(
  update: (level: number) => void,
  onError: (message: string) => void,
  listen = ipc.onMicLevel,
) {
  let active = true;
  const off = listen((rms) => {
    if (active) update(meterLevel(rms));
  }).catch((e) => {
    if (active) onError(String(e));
  });
  return () => {
    active = false;
    void off.then((unlisten) => unlisten?.());
  };
}

// Keep the 20 Hz meter state in the pearl's panel, away from history and
// settings. No webview level subscription while the meter isn't visible.
export function useMicLevel(
  enabled: boolean,
  onError: (message: string) => void,
) {
  const [level, setLevel] = useState(0);
  useEffect(() => {
    if (!enabled) {
      setLevel(0);
      return;
    }
    return watchLevel(setLevel, onError);
  }, [enabled, onError]);
  return enabled ? level : 0;
}
