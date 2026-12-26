import { ModelControl } from "./components/ModelControl";
import { useCallback, useEffect, useRef, useState } from "react";
import * as ipc from "./ipc";
import { insertMessage, settingsPatch } from "./helpers";
import { showsMicrophone } from "./useMicLevel";
import { useCleanupModels } from "./useCleanupModels";
import { gigabytes } from "./useMusicModels";
import { useRadio } from "./useRadio";
import { useDive } from "./useDive";
export type Page =
  | "Dictate"
  | "Dive"
  | "Assistant"
  | "Tasks"
  | "Computer"
  | "Vocabulary"
  | "Delulu FM"
  | "Voice"
  | "Models"
  | "Settings";
export const errorText = (error: unknown) => String(error);
export function useAppState() {
  const [nativeStatus, setStatus] = useState<ipc.Status>();
  const [niri, setNiri] = useState<ipc.NiriShortcut | null>(null);
  const status =
    nativeStatus && niri
      ? {
          ...nativeStatus,
          hotkey: { bound: true, trigger: niri.trigger, error: null, niri },
        }
      : nativeStatus;
  useEffect(() => {
    if (ipc.isMac) return;
    let revision = 0;
    function refresh() {
      const id = ++revision;
      void ipc
        .niriShortcut()
        .then((key) => {
          if (id === revision) setNiri(key?.trigger ? key : null);
        })
        .catch(() => {});
    }
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      ++revision;
      window.removeEventListener("focus", refresh);
    };
  }, []);
  const [cleanupStatus, setCleanupStatus] = useState<ipc.CleanupStatus>();
  const [settings, setSettings] = useState<ipc.Settings>();
  const [microphones, setMicrophones] = useState<ipc.InputDevice[]>([]);
  const [languages, setLanguages] = useState<ipc.Language[]>([]);
  const [models, setModels] = useState<ipc.ModelStatus[]>([]);
  const [page, setPage] = useState<Page>("Dictate");
  const [query, setQuery] = useState("");
  /** Opens a page with a fresh search. */
  const navigate = useCallback((next: Page) => {
    if (next !== "Tasks") setReply(undefined);
    setPage(next);
    setQuery("");
  }, []);
  const [step, setStep] = useState(0);
  const [progress, setProgress] = useState<ipc.ModelDownload>();
  const [downloading, setDownloading] = useState(false);
  const [notice, setNotice] = useState("");
  const [reply, setReply] = useState<{
    ids: string[];
    voice: string;
    stopGeneration: number;
  }>();
  const [stopVersion, setStopVersion] = useState(0);
  const [stopping, setStopping] = useState(false);
  const dive = useDive(page === "Dive", navigate, stopVersion);
  async function stopAll() {
    setStopping(true);
    setReply(undefined);
    // Drop local previews and stop observing even if the daemon is unreachable.
    setStopVersion((v) => v + 1);
    try {
      await ipc.assistant({ op: "stop_all" });
      setNotice("Stop requested for all tasks");
    } catch (e) {
      setNotice(`Could not stop tasks: ${errorText(e)}`);
    } finally {
      setStopping(false);
    }
  }
  const cleanupModels = useCleanupModels(
    page === "Models",
    cleanupStatus,
    setNotice,
  );
  const [recovery, setRecovery] = useState<ipc.TranscriptEvent>();
  const [permission, setPermission] = useState<ipc.InsertStatus>();
  const [historyVersion, setHistoryVersion] = useState(0);
  const hasSettings = useRef(false);
  hasSettings.current = settings != null;
  // Listing microphones can fail while PipeWire restarts; it must never block startup.
  const refreshMicrophones = useCallback(
    () =>
      ipc
        .listMicrophones()
        .then(setMicrophones)
        .catch((e) => setNotice(`Could not list microphones: ${errorText(e)}`)),
    [],
  );
  const refreshModels = useCallback(
    () =>
      ipc
        .listModels()
        .then(setModels)
        .catch((e) => setNotice(errorText(e))),
    [],
  );
  const refreshHistory = useCallback(() => setHistoryVersion((v) => v + 1), []);
  useEffect(() => {
    let active = true;
    const unlisteners: (() => void)[] = [];
    const subscribe = (promise: Promise<() => void>) =>
      promise
        .then((fn) => {
          if (active) unlisteners.push(fn);
          else fn();
        })
        .catch((e) => setNotice(errorText(e)));
    Promise.all([
      ipc.getStatus(),
      ipc.getSettings(),
      ipc.listLanguages(),
      ipc.listModels(),
    ])
      .then(([s, config, langs, available]) => {
        if (active) {
          setStatus(s);
          setSettings(config);
          setLanguages(langs);
          setModels(available);
        }
      })
      .catch((e) => setNotice(errorText(e)));
    subscribe(ipc.onCleanupStatus(setCleanupStatus));
    void ipc
      .getCleanupStatus()
      .then(setCleanupStatus)
      .catch((e) => setNotice(errorText(e)));
    subscribe(
      ipc.onStatus((value) => {
        setStatus(value);
        // A window that started before the daemon has no settings yet: fetch
        // them once the daemon answers.
        if (!hasSettings.current && value.phase !== "error") {
          void Promise.all([
            ipc.getSettings(),
            ipc.listLanguages(),
            ipc.listModels(),
          ])
            .then(([config, langs, available]) => {
              if (!active) return;
              setSettings(config);
              setLanguages(langs);
              setModels(available);
              // The "not running" notice is out of date, and History is there now.
              setNotice("");
              refreshHistory();
            })
            .catch(() => {});
        }
      }),
    );
    subscribe(
      ipc.onTranscript((value) => {
        setRecovery(value);
        setNotice(insertMessage(value.insert));
        refreshHistory();
      }),
    );
    subscribe(
      ipc.onModelDownload((value) => {
        setProgress(value);
        if (value.finished || value.error) {
          setDownloading(false);
          void refreshModels();
        }
      }),
    );
    return () => {
      active = false;
      unlisteners.forEach((fn) => fn());
    };
  }, [refreshModels, refreshHistory]);
  const microphoneVisible = showsMicrophone(page, status?.phase, step);
  useEffect(() => {
    if (!microphoneVisible) return;
    void refreshMicrophones();
    window.addEventListener("focus", refreshMicrophones);
    return () => window.removeEventListener("focus", refreshMicrophones);
  }, [microphoneVisible, refreshMicrophones]);
  useEffect(() => {
    if (!settings) return;
    document.documentElement.dataset.theme = settings.theme;
  }, [settings?.theme]);
  useEffect(() => {
    if (status?.phase !== "needsSetup" || step !== 0) return;
    let active = true;
    ipc.startMicTest().catch((e) => {
      if (active) setNotice(errorText(e));
    });
    return () => {
      active = false;
      void ipc.stopMicTest().catch(() => {});
    };
  }, [status?.phase, step, settings?.microphone]);
  useEffect(() => {
    if (
      settings?.firstRunDone &&
      !settings.cleanupModelOk &&
      !cleanupStatus?.error &&
      cleanupStatus?.state === "missing" &&
      !localStorage.getItem("cleanup-notice")
    ) {
      localStorage.setItem("cleanup-notice", "1");
      setNotice(
        `Download text cleanup (${gigabytes(cleanupStatus.totalBytes)}) at Clean up text.`,
      );
    }
  }, [settings, cleanupStatus]);
  // IPC writes a whole settings object. Serialize edits so a second choice
  // cannot undo the first while its response is still in flight.
  const writes = useRef(Promise.resolve());
  async function update<K extends keyof ipc.Settings>(
    key: K,
    value: ipc.Settings[K],
  ) {
    if (!settings) return;
    writes.current = writes.current.then(async () => {
      try {
        const latest = await ipc.getSettings();
        setSettings(await ipc.setSettings(settingsPatch(latest, key, value)));
      } catch (e) {
        setNotice(errorText(e));
      }
    });
    return writes.current;
  }
  /** Download speech model `id`, by default the selected one. */
  async function download(id = settings?.model) {
    if (!id) return;
    // Starts at 0, so the download belongs to its model from the first moment.
    setProgress({
      id,
      doneBytes: 0,
      totalBytes: 0,
      finished: false,
      error: null,
    });
    setDownloading(true);
    try {
      await ipc.downloadModel(id);
    } catch (e) {
      setDownloading(false);
      setNotice(errorText(e));
      setProgress({
        id,
        doneBytes: 0,
        totalBytes: 0,
        finished: false,
        error: errorText(e),
      });
    }
  }
  async function cancel() {
    try {
      await ipc.cancelDownload();
      setDownloading(false);
      setProgress(undefined);
    } catch (e) {
      setNotice(errorText(e));
    }
  }
  const copy = useCallback(async (text: string) => {
    try {
      await ipc.copyText(text);
      setNotice("Copied to clipboard");
    } catch (e) {
      setNotice(`Could not copy: ${errorText(e)}`);
    }
  }, []);
  const insert = useCallback(async (entry: ipc.HistoryEntry, raw = false) => {
    // The recovery card shows the text that was meant to go in.
    const shown =
      raw && entry.raw != null ? { ...entry, text: entry.raw } : entry;
    try {
      const result = await ipc.reinsert(entry.id, raw);
      setRecovery({ entry: shown, insert: result });
      setNotice(insertMessage(result));
    } catch (e) {
      setRecovery({
        entry: shown,
        insert: { kind: "failed", reason: errorText(e) },
      });
      setNotice(`Could not insert: ${errorText(e)}`);
    }
  }, []);
  const selectedModel = models.find((m) => m.id === settings?.model);
  // A model this version no longer runs was selected: settings now name its
  // replacement. Say so once and download it, so dictation works again.
  const replacing = useRef(false);
  useEffect(() => {
    if (
      !settings?.firstRunDone ||
      !selectedModel?.replaces ||
      selectedModel.downloaded ||
      downloading ||
      replacing.current
    )
      return;
    replacing.current = true;
    setNotice(
      `${selectedModel.replaces} was replaced by ${selectedModel.label}. Downloading it now (${Math.round(selectedModel.bytes / 1000000)} MB).`,
    );
    void download();
  }, [settings?.firstRunDone, selectedModel, downloading]);
  const modelReady =
    selectedModel?.downloaded ||
    (progress != null &&
      progress.id === settings?.model &&
      progress.finished &&
      !progress.error);
  const trigger = status?.hotkey.trigger ?? "Not assigned";
  const modelProps = {
    settings,
    models,
    selectedModel,
    progress,
    downloading,
    modelReady,
    update,
    download,
    cancel,
  };
  const modelControl = <ModelControl {...modelProps} />;
  const radio = useRadio(
    Boolean(settings?.radio),
    page === "Delulu FM",
    setNotice,
  );
  return {
    status,
    dive,
    cleanupStatus,
    cleanupModels,
    setStatus,
    setNiri,
    settings,
    microphones,
    languages,
    models,
    historyVersion,
    page,
    navigate,
    stopAll,
    stopping,
    stopVersion,
    reply,
    setReply,
    query,
    setQuery,
    step,
    setStep,
    notice,
    setNotice,
    recovery,
    setRecovery,
    permission,
    setPermission,
    refreshHistory,
    update,
    copy,
    insert,
    modelReady,
    trigger,
    modelProps,
    modelControl,
    radio,
  };
}
export type AppState = ReturnType<typeof useAppState>;
