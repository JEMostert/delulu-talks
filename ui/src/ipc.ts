import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type UnlistenFn } from "@tauri-apps/api/event";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
// The mock is only reachable in Vite development outside a Tauri window.
const mock =
  import.meta.env.DEV &&
  typeof window !== "undefined" &&
  !("__TAURI_INTERNALS__" in window)
    ? import("./mock")
    : null;
const invoke: typeof tauriInvoke = async (command, args) =>
  mock
    ? (await mock).invoke(command, args as Record<string, unknown> | undefined)
    : tauriInvoke(command, args);
const listen: typeof tauriListen = async (event, handler, options) =>
  mock
    ? (await mock).listen(event, handler)
    : tauriListen(event, handler, options);
export type Phase =
  | "needsSetup"
  | "loadingModel"
  | "idle"
  | "recording"
  | "transcribing"
  | "error";
export type NiriShortcut = { trigger: string; hold: boolean };
export type HotkeyStatus = {
  niri?: NiriShortcut;
  bound: boolean;
  trigger: string | null;
  error: string | null;
};
export type InsertStatus = { ready: boolean; error: string | null };
export type Status = {
  phase: Phase;
  dataDir: string;
  message: string | null;
  hotkey: HotkeyStatus;
  insert: InsertStatus;
  backend: string | null;
  model: string | null;
};
export type InsertResult =
  | { kind: "pasted" }
  | { kind: "copied"; reason: string | null }
  | { kind: "failed"; reason: string }
  | { kind: "skipped" };
export type Settings = {
  version: number;
  microphone: string | null;
  startAtLogin: boolean;
  model: string;
  language: string;
  /** The languages Automatic may pick from; never empty. */
  allowedLanguages: string[];
  insert: "shift-insert" | "ctrl-v" | "ctrl-shift-v" | "off";
  theme: "system" | "light" | "dark";
  overlay: boolean;
  firstRunDone: boolean;
  cleanup: boolean;
  /** Carry what recent dictations were about to the next one. */
  smartContext: boolean;
  cleanupModel: string;
  cleanupModelOk: boolean;
  /** Show the optional Delulu FM radio. */
  radio: boolean;
  /** Delete transcripts older than this many days; 0 keeps them forever. */
  historyRetentionDays: number;
};
export type InputDevice = { id: string; name: string; isDefault: boolean };
export type Language = { code: string; name: string };
export type Engine = "whisper" | "parakeet";
export type ModelStatus = {
  id: string;
  label: string;
  engine: Engine;
  bytes: number;
  downloaded: boolean;
  /** Short licence name. */
  license: string;
  /** Who made the model, shown with its licence at download; null when not needed. */
  credit: string | null;
  licenseUrl: string | null;
  /** A retired model this one replaces, while its files are still here. */
  replaces: string | null;
};
export type VoiceStatus = {
  cliPath?: string;
  /** `delulu speak` can speak now. */
  ready: boolean;
  installing: boolean;
  /** The voice model is downloaded. */
  model: boolean;
  /** The voice engine (delulu-engine) is installed. */
  engine: boolean;
  /** Agents' voice and Delulu FM's host, like "F1" or "M1". */
  voice: string;
  radioVoice: string;
  voices: string[];
  modelLabel: string;
  modelBytes: number;
  /** Shown before the download, as the model's licence requires. */
  terms: { name: string; url: string; credit: string; text: string };
};
export type CleanupModel = {
  id: string;
  label: string;
  bytes: number;
  license: string;
  url: string;
  downloaded: boolean;
  default: boolean;
};
export type CleanupStatus = {
  model: string;
  state: "off" | "missing" | "downloading" | "loading" | "ready" | "error";
  doneBytes: number;
  totalBytes: number;
  error: string | null;
  backend: string | null;
};
export type HistoryEntry = {
  raw?: string;
  cleanupMs?: number;
  /** What cleanup thought it was about, like "programming". */
  topic?: string;
  id: string;
  createdAt: number;
  text: string;
  language: string;
  model: string;
  audioMs: number;
  sttMs: number;
  totalMs: number;
};
export type TranscriptEvent = { entry: HistoryEntry; insert: InsertResult };
export type ModelDownload = {
  id: string;
  doneBytes: number;
  totalBytes: number;
  finished: boolean;
  error: string | null;
};
export type Shelf = {
  id: string;
  name: string;
  enabled: boolean;
  terms: string[];
};
/** A ready-made shelf not added yet. */
export type Preset = { key: string; name: string; terms: string[] };
export type Vocabulary = {
  version: number;
  shelves: Shelf[];
  /** Starter shelves the user hasn't added yet. */
  presets: Preset[];
  /** Distinct terms on enabled shelves. */
  activeTerms: number;
  /** How many of those the cleanup prompt uses; it caps count and length. */
  usedTerms: number;
};
export const getVocabulary = () => invoke<Vocabulary>("get_vocabulary");
export const addShelf = (name: string) =>
  invoke<Vocabulary>("add_shelf", { name });
export const addPresetShelf = (key: string) =>
  invoke<Vocabulary>("add_preset_shelf", { key });
export const renameShelf = (id: string, name: string) =>
  invoke<Vocabulary>("rename_shelf", { id, name });
export const deleteShelf = (id: string) =>
  invoke<Vocabulary>("delete_shelf", { id });
export const setShelfEnabled = (id: string, enabled: boolean) =>
  invoke<Vocabulary>("set_shelf_enabled", { id, enabled });
/** `text` may hold several terms separated by commas or newlines. */
export const addTerms = (id: string, text: string) =>
  invoke<Vocabulary>("add_terms", { id, text });
export const removeTerm = (id: string, term: string) =>
  invoke<Vocabulary>("remove_term", { id, term });
export const getVoiceStatus = () => invoke<VoiceStatus>("get_voice_status");
export const installVoiceModel = () => invoke<void>("install_voice_model");
export const setVoice = (role: "agent" | "radio", voice: string) =>
  invoke<void>("set_voice", { role, voice });
export type VoiceSample = { voice: string; lang: "en" | "nl"; text: string };
export const previewVoice = (id: number, sample: VoiceSample) =>
  invoke<ArrayBuffer>("preview_voice", { id, ...sample });
export const stopVoicePreview = (id: number) =>
  invoke<void>("stop_voice_preview", { id });
export const onVoiceHidden = (stop: () => void) => listen("voice-hidden", stop);
export type TaskKind =
  "draft" | "editor" | "actions" | "tests" | "transcribe" | "report";
export type Task = {
  truncated: boolean;
  canSave: boolean;
  canPause: boolean;
  stopping: boolean;
  id: string;
  kind: TaskKind;
  status:
    | "queued"
    | "running"
    | "blocked"
    | "paused"
    | "cancelled"
    | "failed"
    | "done"
    | "interrupted";
  progress: number;
  resource: string;
  depends: string[];
  detail: string;
  result: string;
  created: number;
  title: string;
};
export type Workflow = { name: string; audio: string; project: string };
export type Queue = {
  stopGeneration: number;
  submitted: string[];
  workers: number;
  capacity: number;
  waiting: number;
  tasks: Task[];
  workflows: Workflow[];
};
export type Submission =
  | {
      op: "submit";
      depends?: string[];
      job:
        | { kind: "draft" | "editor" | "actions"; text: string }
        | { kind: "transcribe"; path: string };
    }
  | {
      op: "submit";
      depends?: string[];
      job: { kind: "tests"; path: string };
      trusted: true;
    }
  | {
      op: "workflow";
      audio: string;
      project: string;
      remember?: string;
      trusted: true;
    };
export type TaskRequest =
  | Submission
  | { op: "list" | "stop_all" | "clear" }
  | { op: "pause" | "resume" | "cancel" | "save"; id: string }
  | { op: "workers"; count: number }
  | { op: "forget"; name: string };
export const assistant = (request: TaskRequest) =>
  invoke<Queue>("assistant", { request });
export const taskResult = (id: string) =>
  invoke<Pick<Task, "result" | "detail">>("assistant", {
    request: { op: "result", id },
  });
export const assistantVoice = (action: "start" | "stop" | "cancel") =>
  invoke<string>("assistant_voice", { action });
export type DiveChoice = {
  instance: string;
  model: string;
  options: Record<string, string>;
};
export type DiveProfile = {
  choice: DiveChoice;
  pauseMs: number;
};
export type DiveProvider = {
  id: string;
  name: string;
  models: {
    id: string;
    label: string;
    effort: null | { id: string; values: string[]; default: string | null };
  }[];
};
export type DiveCard = {
  title: string;
  text: string;
  items: string[];
  rows: [string, string][];
  bars: [string, number][];
};
export type DiveRequest =
  | {
      op:
        | "status"
        | "start"
        | "end"
        | "continuous"
        | "listen"
        | "finish"
        | "cancel"
        | "check"
        | "forget"
        | "disconnect"
        // Stop the current job. Listening and the chat continue.
        | "halt"
        // While waiting for approval: copy the same code, or show T3's page again.
        | "recopy"
        | "reopen"
        // Open T3 Code, or the thread in it that has a question.
        | "launch"
        | "review";
    }
  | { op: "connect"; url: string; assisted: boolean; remember: boolean }
  | { op: "retry" }
  | { op: "options"; captions: boolean }
  | { op: "configure"; profile: DiveProfile }
  | { op: "send"; text: string; local: boolean };
export type DiveSnapshot = {
  active: boolean;
  phase:
    | "off"
    | "idle"
    | "listening"
    | "working"
    | "thinking"
    | "attention"
    | "done"
    | "error";
  level: number;
  overlay: boolean;
  captions: boolean;
  transcript: string;
  reply: string;
  error: string;
  t3: boolean;
  connecting: boolean;
  assisted: boolean;
  approvalSeconds: number | null;
  /** The one-time code: on the clipboard, or replaced by a newer copy. */
  code: "copied" | "replaced" | null;
  /** T3 Code is open on this computer. */
  running: boolean;
  /** A saved sign-in exists, even while T3 Code is closed. */
  saved: boolean;
  remembered: boolean;
  restoring: boolean;
  keyring: boolean;
  endpoint: string;
  /** The one T3 Code thread behind this chat. */
  thread: string | null;
  busy: boolean;
  /** Requests lined up behind the current one, at most 16. */
  waiting: number;
  /** What the model last wrote about the work in progress. */
  note: string;
  /** It asked something in T3 Code itself. */
  question: boolean;
  asked: string;
  continuous: boolean;
  /** Dictation has the microphone. Listening resumes by itself. */
  paused: boolean;
  providers: DiveProvider[];
  profile: DiveProfile | null;
  messages: { user: boolean; text: string; card: DiveCard | null }[];
  card: { title: string; rows: { label: string; value: string }[] } | null;
};
export const dive = (request: DiveRequest) =>
  invoke<DiveSnapshot>("dive", { request });
export const onDiveReview = (fn: () => void) => listen("dive-review", fn);
export const onDiveChanged = (fn: () => void) => listen("dive-changed", fn);
export type DesktopWindow = {
  id: string;
  token: string;
  title: string | null;
  app_id: string | null;
  pid: number | null;
  workspace_id: string | null;
  focused: boolean;
  width: number;
  height: number;
  protocol: "wayland" | "xwayland" | "unknown";
};
export type Desktop = {
  stopGeneration: number;
  connected: boolean;
  version: string | null;
  revision: number;
  capture: boolean;
  input: boolean;
  reason: string;
  windows: DesktopWindow[];
};
export const computer = (stopGeneration?: number) =>
  invoke<Desktop>("assistant", { request: { op: "computer", stopGeneration } });
export type Capture = {
  token: string;
  width: number;
  height: number;
  png: string;
};
export const captureWindow = (token: string) =>
  invoke<Capture>("assistant", { request: { op: "capture", token } });
export const listCleanupModels = () =>
  invoke<CleanupModel[]>("list_cleanup_models");
export async function downloadCleanupModel(
  id: string,
  onProgress: (done: number) => void,
) {
  const progress = mock ? { onmessage: onProgress } : new Channel<number>();
  progress.onmessage = onProgress;
  await invoke("download_cleanup_model", { id, progress });
}
export const cancelCleanupModel = () => invoke<void>("cancel_cleanup_model");
export const getCleanupStatus = () =>
  invoke<CleanupStatus>("get_cleanup_status");
export const startCleanup = () => invoke<void>("start_cleanup");
export const cancelCleanupDownload = () =>
  invoke<void>("cancel_cleanup_download");
export const onCleanupStatus = (
  fn: (value: CleanupStatus) => void,
): Promise<UnlistenFn> =>
  listen<CleanupStatus>("cleanup-status", (e) => fn(e.payload));
export const getStatus = () => invoke<Status>("get_status");
export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) =>
  invoke<Settings>("set_settings", { settings });
export const listMicrophones = () => invoke<InputDevice[]>("list_microphones");
export const listLanguages = () => invoke<Language[]>("list_languages");
export const listModels = () => invoke<ModelStatus[]>("list_models");
export const downloadModel = (id: string) =>
  invoke<void>("download_model", { id });
export const cancelDownload = () => invoke<void>("cancel_download");
export const startMicTest = () => invoke<void>("start_mic_test");
export const stopMicTest = () => invoke<void>("stop_mic_test");
export const startDictation = () => invoke<void>("start_dictation");
export const stopDictation = () => invoke<void>("stop_dictation");
export const prepareInsert = () => invoke<InsertStatus>("prepare_insert");
export const niriShortcut = () => invoke<NiriShortcut | null>("niri_shortcut");
export const setNiriShortcut = (current: string, trigger: string) =>
  invoke<NiriShortcut>("set_niri_shortcut", { current, trigger });
export const changeHotkey = () => invoke<void>("change_hotkey");
export const getHistory = (query: string | null, limit: number) =>
  invoke<HistoryEntry[]>("get_history", { query, limit });
export type HistoryPage = { entries: HistoryEntry[]; total: number };
export const getHistoryPage = (
  query: string | null,
  since: number | null,
  offset: number,
  limit: number,
) => invoke<HistoryPage>("get_history_page", { query, since, offset, limit });
export const deleteHistory = (id: string) =>
  invoke<void>("delete_history", { id });
export const clearHistory = () => invoke<void>("clear_history");
export const copyText = (text: string) => invoke<void>("copy_text", { text });
/** `raw` inserts what was said before cleanup, when the entry has it. */
export const reinsert = (id: string, raw = false) =>
  invoke<InsertResult>("reinsert", { id, raw });
export const finishFirstRun = () => invoke<void>("finish_first_run");
export const openProjectPage = () =>
  mock
    ? Promise.resolve(
        window.open(
          "https://github.com/JEMostert/delulu-talks",
          "_blank",
          "noopener",
        ),
      ).then(() => {})
    : openUrl("https://github.com/JEMostert/delulu-talks");
/** Open a folder in the file manager. */
export const openFolder = (path: string) =>
  mock ? Promise.resolve() : openPath(path);
/** Open a model's licence page in the browser. */
export const openLicence = (url: string) =>
  mock
    ? Promise.resolve(window.open(url, "_blank", "noopener")).then(() => {})
    : openUrl(url);
export const onStatus = (fn: (value: Status) => void): Promise<UnlistenFn> =>
  listen<Status>("status", (e) => fn(e.payload));
export const onMicLevel = (fn: (value: number) => void): Promise<UnlistenFn> =>
  listen<number>("mic-level", (e) => fn(e.payload));
export const onTranscript = (
  fn: (value: TranscriptEvent) => void,
): Promise<UnlistenFn> =>
  listen<TranscriptEvent>("transcript", (e) => fn(e.payload));
export const onModelDownload = (
  fn: (value: ModelDownload) => void,
): Promise<UnlistenFn> =>
  listen<ModelDownload>("model-download", (e) => fn(e.payload));

export type RadioKind = "song" | "break";
export type RadioFeedback = "like" | "dislike";
export type RadioItem = {
  id: string;
  kind: RadioKind;
  title: string;
  subtitle: string;
  lyrics: string | null;
  script: string | null;
  seconds: number;
  request: string | null;
  replay: boolean;
  imported: boolean;
  /** The genre and mood the song was drawn with; null for requests, host
   * breaks and songs from before the mix. */
  genre: string | null;
  mood: string | null;
  /** The genre came from outside the listener's pool (the surprise chance). */
  surprise: boolean;
  feedback: RadioFeedback | null;
  /** Kept out of clean-up; listed in `Radio.saved`. */
  saved: boolean;
};
/** One genre or mood of the mix. `custom` is set by the station: the listener
 * added it. Catalogue entries cannot be removed, only turned off. */
export type RadioChoice = { name: string; on: boolean; custom: boolean };
/** What the listener steers. Each new song draws one enabled genre (or, with
 * `surprise` percent chance, one that is off), one enabled mood, and a value for
 * every "any". No genre on = any genre. Applies to songs not written yet. */
export type RadioMix = {
  genres: RadioChoice[];
  moods: RadioChoice[];
  /** 0–100. */
  surprise: number;
  vocals: "any" | "vocal" | "instrumental";
  energy: "any" | "low" | "medium" | "high";
  /** Each song's length is drawn between these, in seconds, within
   * `Radio.lengthLimits`; equal values give a fixed length. */
  lengthMinSeconds: number;
  lengthMaxSeconds: number;
  host: "off" | "sometimes" | "often";
  language: string;
  /** Optional free text every song is written around. */
  theme: string;
};
/** A named mix. Built-in stations cannot be renamed or deleted. */
export type RadioStation = {
  id: string;
  name: string;
  builtin: boolean;
  /** The mix sounds like this station now. */
  active: boolean;
};
/** Only `genre` is drawn until unlocked, or for `left` more songs. */
export type RadioLock = { genre: string; left: number | null };
export type RadioRequest = {
  id: string;
  text: string;
  createdAt: number;
  answeredBy?: string;
};
export type RadioReadiness = {
  music: {
    /** The delulu-engine binary (music role) is installed. */
    engine: boolean;
    /** ACE-Step's files: text encoder + turbo DiT + VAE, and its language models. */
    ace: { xl: boolean; turbo: boolean; lmSmall: boolean; lmLarge: boolean };
    /** The compute device the engine found. */
    device: string | null;
    /** A graphics card; the processor alone is far too slow. */
    gpu: boolean;
  };
  writer: boolean;
  voice: boolean;
};
export type Radio = {
  available: boolean;
  error: string | null;
  onAir: boolean;
  playing: boolean;
  /** Silent while you dictate. */
  held: boolean;
  volume: number;
  now: RadioItem | null;
  /** Seconds into `now`. */
  position: number;
  queue: RadioItem[];
  history: RadioItem[];
  making: {
    kind: RadioKind;
    step: "writing" | "music" | "voice";
    title: string | null;
    request: string | null;
    since: number;
    /** Music only: overall 0..1. */
    progress: number | null;
    phase: "loading" | "score" | "composing" | "shaping" | "rendering" | null;
    /** ACE-Step's first song with this engine build: the graphics driver
     * prepares its shaders once, which takes a few minutes. */
    preparing: boolean;
    /** What the song being made was drawn to be (songs only). */
    genre: string | null;
    mood: string | null;
    surprise: boolean;
  } | null;
  lastError: string | null;
  requests: RadioRequest[];
  mix: RadioMix;
  /** Built-in stations first, then the listener's. */
  stations: RadioStation[];
  /** Saved songs, newest first. */
  saved: RadioItem[];
  lock: RadioLock | null;
  /** Songs a genre lock lasts when `radioLock` gets no count. */
  lockSongs: number;
  /** Genre (lowercase) → draw weight from likes and dislikes, 0.25–4; a genre
   * that is absent weighs 1. */
  weights: Record<string, number>;
  /** The song lengths the mix may ask for (seconds, 60–300); both engines reach
   * them. */
  lengthLimits: { min: number; max: number };
  lastSongSeconds: number | null;
  lastSongAudioSeconds: number | null;
  readiness: RadioReadiness | null;
  music: RadioMusic;
};
export type MusicEngine = "acestep" | "acestep-xl";
export type AceLm = "auto" | "0.6b" | "4b";
export type RadioMusic = {
  engine: MusicEngine;
  aceLm: AceLm;
  aceWarm?: string;
};
export const radioMusic = (engine: MusicEngine, aceLm: AceLm) =>
  invoke<Radio>("radio_music", { engine, aceLm });
export const getRadio = () => invoke<Radio>("get_radio");
export const checkRadio = () => invoke<Radio>("check_radio");
export const radioPlay = () => invoke<Radio>("radio_play");
export const radioPause = () => invoke<Radio>("radio_pause");
export const radioOff = () => invoke<Radio>("radio_off");
export const radioSkip = () => invoke<Radio>("radio_skip");
export const radioVolume = (volume: number) =>
  invoke<void>("radio_volume", { volume });
export const radioMix = (mix: RadioMix) => invoke<Radio>("radio_mix", { mix });
/** A random mix (a few genres and moods, surprise 0–40 %), rolled by the station. */
export const radioShuffle = () => invoke<Radio>("radio_shuffle");
/** Save the mix as a station; a station of yours with that name is updated. */
export const radioStationSave = (name: string) =>
  invoke<Radio>("radio_station_save", { name });
export const radioStationRename = (id: string, name: string) =>
  invoke<Radio>("radio_station_rename", { id, name });
export const radioStationDelete = (id: string) =>
  invoke<Radio>("radio_station_delete", { id });
/** Tune the mix to a station; host and language stay. */
export const radioStationActivate = (id: string) =>
  invoke<Radio>("radio_station_activate", { id });
/** Like or dislike a song (null takes it back); moves its genre's weight.
 * Disliking the song on air also skips it. */
export const radioFeedback = (id: string, feedback: RadioFeedback | null) =>
  invoke<Radio>("radio_feedback", { id, feedback });
/** Forget likes and dislikes of one genre, or all with null. */
export const radioResetFeedback = (genre: string | null = null) =>
  invoke<Radio>("radio_reset_feedback", { genre });
/** Stay on the genre of the song on air: `songs` songs (null: `lockSongs`),
 * or until unlocked with 0. */
export const radioLock = (songs: number | null = null) =>
  invoke<Radio>("radio_lock", { songs });
export const radioUnlock = () => invoke<Radio>("radio_unlock");
/** Keep a song (any item id) out of clean-up. */
export const radioSave = (id: string) => invoke<Radio>("radio_save", { id });
export const radioUnsave = (id: string) =>
  invoke<Radio>("radio_unsave", { id });
/** Play a saved song now, as a replay; starts the station if it was off. */
export const radioPlaySaved = (id: string) =>
  invoke<Radio>("radio_play_saved", { id });
export const radioRequest = (text: string) =>
  invoke<Radio>("radio_request", { text });
export type ModelTerms = {
  name: string;
  url: string;
  credit: string;
  text: string;
};
export type MusicModelRow = {
  id: string;
  engine: "acestep";
  label: string;
  license: string;
  bytes: number;
  state: "missing" | "downloading" | "ready";
  terms: ModelTerms | null;
  /** Why this model's last download failed. */
  error?: string | null;
};
/** Every music model, and the download in progress (over all its models). */
export type MusicModel = {
  models: MusicModelRow[];
  doneBytes: number;
  totalBytes: number;
  error: string | null;
  /** This window cannot see or change the music models (a daemon's client). */
  unavailable?: boolean;
};
export const getMusicModel = () => invoke<MusicModel>("get_music_model");
/** Download these models one after another; already downloaded ones are skipped. */
export const downloadMusicModel = (ids: string[]) =>
  invoke<MusicModel>("download_music_model", { ids });
export const cancelMusicDownload = () => invoke<void>("cancel_music_download");
export const deleteMusicModel = (id: string) =>
  invoke<MusicModel>("delete_music_model", { id });
export const onMusicModel = (
  fn: (value: MusicModel) => void,
): Promise<UnlistenFn> =>
  listen<MusicModel>("music-model", (e) => fn(e.payload));
export const onRadio = (fn: (value: Radio) => void): Promise<UnlistenFn> =>
  listen<Radio>("radio", (e) => fn(e.payload));
export const onRadioError = (
  fn: (value: string) => void,
): Promise<UnlistenFn> => listen<string>("radio-error", (e) => fn(e.payload));

export const isMac =
  typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

export const checkUpdate = () => invoke<string | null>("check_update");
export async function installUpdate(onProgress: (message: string) => void) {
  const progress = new Channel<string>();
  progress.onmessage = onProgress;
  await invoke("install_update", { progress });
}
