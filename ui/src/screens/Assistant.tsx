import { useCallback, useEffect, useRef, useState } from "react";
import { IconButton, Line, Select, Switch, Tag } from "../components/Controls";
import { Icon, type IconName } from "../components/Icon";
import * as ipc from "../ipc";
import { Pearl } from "../pearl/Pearl";
import type { AppState } from "../state";
import { finished, tasks, useQueue, workflowShortcut } from "../work";

type Mode = "text" | "transcribe" | "tests" | "workflow";
type Destination = "draft" | "actions" | "editor";
const modes: { mode: Mode; icon: IconName; title: string; hint: string }[] = [
  {
    mode: "text",
    icon: "assistant",
    title: "Text or voice",
    hint: "Save a draft or find action items",
  },
  {
    mode: "transcribe",
    icon: "voice",
    title: tasks.transcribe,
    hint: "Use a local WAV recording",
  },
  {
    mode: "tests",
    icon: "box",
    title: tasks.tests,
    hint: "Check a trusted Cargo project",
  },
  {
    mode: "workflow",
    icon: "tasks",
    title: "Meeting report",
    hint: "Combine notes and test results",
  },
];

// Recording never routes through Dictate. A late transcript must not populate
// the next draft after cancelling, hiding the window, or pressing Stop all.
function useVoice(
  append: (value: string) => void,
  stopVersion: string,
  idle: boolean,
) {
  const [phase, setPhase] = useState<
    "idle" | "starting" | "recording" | "transcribing"
  >("idle");
  const [error, setError] = useState("");
  const active = useRef<symbol | null>(null);
  const cancel = useCallback(() => {
    if (active.current === null) return;
    active.current = null;
    setPhase("idle");
    void ipc.assistantVoice("cancel").catch((e) => setError(String(e)));
  }, []);
  useEffect(() => {
    const hidden = () => {
      if (document.hidden) cancel();
    };
    document.addEventListener("visibilitychange", hidden);
    const off = ipc.onVoiceHidden(cancel).catch(() => undefined);
    return () => {
      document.removeEventListener("visibilitychange", hidden);
      void off.then((fn) => fn?.());
      cancel();
    };
  }, [cancel, stopVersion]);
  useEffect(() => {
    if (!idle) cancel();
  }, [cancel, idle]);
  // Ask for the transcript before the recorder's one-minute safety cutoff.
  useEffect(() => {
    if (phase !== "recording") return;
    const timer = setTimeout(() => void toggle(), 55_000);
    return () => clearTimeout(timer);
  }, [phase]);

  async function toggle() {
    if (phase === "recording" && !active.current) return;
    setError("");
    const start = phase === "idle";
    const token = (active.current = Symbol());
    setPhase(start ? "starting" : "transcribing");
    try {
      const text = await ipc.assistantVoice(start ? "start" : "stop");
      if (active.current !== token) return;
      if (start) {
        setPhase("recording");
        return;
      }
      if (text.trim()) append(text.trim());
      else setError("I didn’t hear anything. Try again or type below.");
    } catch (e) {
      if (active.current !== token) return;
      setError(String(e));
    }
    active.current = null;
    setPhase("idle");
  }
  return { phase, error, toggle, cancel };
}

export function Assistant({ state }: { state: AppState }) {
  const { stopping, stopVersion, navigate, modelReady, status, setReply } =
    state;
  const { queue, act, error, busy } = useQueue(stopping);
  const [mode, setMode] = useState<Mode>("text");
  const [destination, setDestination] = useState<Destination>("draft");
  const [text, setText] = useState("");
  const [audio, setAudio] = useState("");
  const [project, setProject] = useState("");
  const [remember, setRemember] = useState("");
  const [trusted, setTrusted] = useState(false);
  const [after, setAfter] = useState("");
  const [speak, setSpeak] = useState(false);
  const [speaker, setSpeaker] = useState<string>();
  useEffect(() => {
    void ipc
      .getVoiceStatus()
      .then((v) =>
        setSpeaker(v.ready && v.engine && v.model ? v.voice : undefined),
      )
      .catch(() => setSpeaker(undefined));
  }, []);
  const voice = useVoice(
    (t) => setText((s) => (s ? s + " " + t : t)),
    `${stopVersion}/${queue?.stopGeneration}`,
    status?.phase === "idle",
  );
  const listening = voice.phase !== "idle";
  const disabled = busy || listening;
  const hasAudio = mode === "transcribe" || mode === "workflow";
  const hasTests = mode === "tests" || mode === "workflow";
  const choices =
    queue?.tasks.filter((t) => !finished(t) || t.id === after) ?? [];
  const missing = after && !choices.some((t) => t.id === after);
  const shortcut =
    mode === "text"
      ? workflowShortcut(text, queue?.workflows ?? [])
      : undefined;
  const full =
    !!queue && queue.waiting + (mode === "workflow" ? 4 : 1) > queue.capacity;
  const ready =
    !!queue &&
    !missing &&
    !full &&
    !disabled &&
    (mode !== "text" || !!text.trim()) &&
    (!hasAudio || audio.startsWith("/")) &&
    (!hasTests || (trusted && project.startsWith("/")));

  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  function choose(mode: Mode, saved?: ipc.Workflow) {
    setTrusted(false);
    setAfter("");
    setMode(mode);
    if (saved) {
      setAudio(saved.audio);
      setProject(saved.project);
      setRemember("");
    }
  }

  async function submit() {
    if (!ready) return;
    let request: ipc.Submission;
    switch (mode) {
      case "text":
        request = { op: "submit", job: { kind: destination, text } };
        break;
      case "transcribe":
        request = { op: "submit", job: { kind: mode, path: audio } };
        break;
      case "tests":
        request = {
          op: "submit",
          job: { kind: mode, path: project },
          trusted: true,
        };
        break;
      case "workflow":
        request = {
          op: "workflow",
          audio,
          project,
          remember: remember.trim() || undefined,
          trusted: true,
        };
        break;
    }
    if (after && request.op === "submit") request.depends = [after];
    setTrusted(false);
    const response = await act(request);
    if (!mounted.current || !response) return;
    setReply(
      speak && speaker
        ? {
            ids: response.submitted,
            voice: speaker,
            stopGeneration: response.stopGeneration,
          }
        : undefined,
    );
    navigate("Tasks");
  }

  return (
    <div className="screen work">
      <header className="screen-head">
        <h1>Assistant</h1>
        {queue && (
          <Tag tone={full ? "warn" : "plain"}>
            {queue.waiting} / {queue.capacity} waiting
          </Tag>
        )}
        <button className="button small" onClick={() => navigate("Tasks")}>
          View tasks <Icon name="chevron" size={14} />
        </button>
      </header>
      <div className="work-columns">
        <div className="work-side">
          <section className="glass-card">
            <h2 className="card-label">New task</h2>
            {modes.map((m) => (
              <button
                key={m.mode}
                className="work-option"
                type="button"
                aria-pressed={mode === m.mode}
                onClick={() => choose(m.mode)}
                disabled={disabled}
              >
                <Icon name={m.icon} />
                <span>
                  <b>{m.title}</b>
                  <small>{m.hint}</small>
                </span>
                <Icon name="chevron" size={15} />
              </button>
            ))}
          </section>
          <section className="glass-card">
            <h2 className="card-label">Saved workflows</h2>
            <p className="work-note">
              {queue?.workflows.length
                ? "Say or type “Run workflow” followed by a name to review its paths."
                : "Name a meeting report to reuse its paths here."}
            </p>
            {queue?.workflows.map((w) => (
              <div key={w.name} className="workflow">
                <button
                  type="button"
                  className="work-option"
                  disabled={disabled}
                  onClick={() => choose("workflow", w)}
                >
                  <Icon name="history" />
                  <span>
                    <b>{w.name}</b>
                    <small>{w.project}</small>
                  </span>
                </button>
                <IconButton
                  icon="trash"
                  label={`Forget ${w.name}`}
                  disabled={disabled}
                  onClick={() => void act({ op: "forget", name: w.name })}
                />
              </div>
            ))}
          </section>
        </div>
        <form
          className="glass-card work-form"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          {mode === "text" ? (
            <>
              <div className="well work-voice">
                <Pearl
                  className="work-pearl"
                  mode={
                    voice.phase === "starting" ? "loadingModel" : voice.phase
                  }
                  label={voice.phase}
                />
                <div>
                  <h2>
                    {voice.phase === "recording"
                      ? "Listening…"
                      : voice.phase === "transcribing"
                        ? "Writing it down…"
                        : "Tell me what to work on"}
                  </h2>
                  <p>
                    {voice.phase === "recording"
                      ? "I’ll stop after 55 seconds. You can edit the text before sending."
                      : !listening && !modelReady
                        ? "Set up a speech model in Models to use voice."
                        : !listening && status?.phase !== "idle"
                          ? "Voice is available when Dictate is ready."
                          : "Review the text before sending it to Tasks."}
                  </p>
                  <div className="work-actions">
                    <button
                      type="button"
                      className="button small"
                      disabled={
                        !queue ||
                        busy ||
                        (listening
                          ? voice.phase !== "recording"
                          : !modelReady || status?.phase !== "idle")
                      }
                      onClick={() => void voice.toggle()}
                    >
                      <Icon name={listening ? "check" : "mic"} size={16} />
                      {listening ? "Finish" : "Record voice"}
                    </button>
                    {listening && (
                      <button
                        type="button"
                        className="button small"
                        onClick={voice.cancel}
                      >
                        Discard
                      </button>
                    )}
                  </div>
                </div>
              </div>
              {voice.error && (
                <p className="work-error" role="alert">
                  {voice.error}
                </p>
              )}
              <textarea
                className="try-text"
                aria-label="Task text"
                placeholder="Type here or record your voice…"
                value={text}
                readOnly={disabled}
                onChange={(e) => setText(e.target.value)}
              />
              {shortcut && (
                <button
                  type="button"
                  className="button work-review"
                  disabled={disabled}
                  onClick={() => choose("workflow", shortcut)}
                >
                  <Icon name="tasks" size={16} /> Review “{shortcut.name}”
                </button>
              )}
              <Line label="What to do" htmlFor="task-kind">
                <Select
                  id="task-kind"
                  value={destination}
                  disabled={disabled}
                  onChange={(value) => setDestination(value as Destination)}
                >
                  {(["draft", "actions", "editor"] as const).map((d) => (
                    <option key={d} value={d}>
                      {tasks[d]}
                    </option>
                  ))}
                </Select>
              </Line>
              <p className="muted">
                {destination === "editor"
                  ? "If independent input is unavailable, you can save the draft to a file in Tasks."
                  : destination === "actions"
                    ? "Find commitments in the text and show them in Tasks."
                    : "Delulu will create a new local file with this text."}
              </p>
            </>
          ) : (
            <>
              <h2>{modes.find((m) => m.mode === mode)?.title}</h2>
              {mode === "workflow" && (
                <p className="muted">
                  Transcription and project tests can run together. Delulu
                  extracts action items from the transcript and saves the report
                  only if tests pass.
                </p>
              )}
              {hasAudio && (
                <label>
                  Recording · mono 16 kHz, 16-bit PCM WAV
                  <input
                    value={audio}
                    disabled={busy}
                    onChange={(e) => setAudio(e.target.value)}
                    placeholder="/path/to/meeting.wav"
                    spellCheck={false}
                  />
                </label>
              )}
              {hasTests && (
                <label>
                  Cargo project folder
                  <input
                    value={project}
                    disabled={busy}
                    onChange={(e) => {
                      setTrusted(false);
                      setProject(e.target.value);
                    }}
                    placeholder="/path/to/project"
                    spellCheck={false}
                  />
                </label>
              )}
              {mode === "workflow" && (
                <label>
                  Save these paths for next time
                  <input
                    value={remember}
                    disabled={busy}
                    onChange={(e) => setRemember(e.target.value)}
                    placeholder="Workflow name (optional)"
                  />
                  {queue?.workflows.some((w) => w.name === remember.trim()) && (
                    <small className="work-error">
                      Running this workflow will update the saved paths for “
                      {remember.trim()}”.
                    </small>
                  )}
                </label>
              )}
              {hasTests && (
                <label className="work-trust">
                  <input
                    type="checkbox"
                    checked={trusted}
                    disabled={busy || !project.startsWith("/")}
                    onChange={(e) => setTrusted(e.target.checked)}
                  />
                  <span>
                    I trust this project to run code on my computer. Delulu will
                    run <code>cargo test --offline --locked</code>.
                  </span>
                </label>
              )}
            </>
          )}
          {mode !== "workflow" && (choices.length > 0 || after) && (
            <Line label="Wait for" htmlFor="task-after">
              <Select
                id="task-after"
                value={after}
                disabled={disabled}
                onChange={(id) => {
                  setTrusted(false);
                  setAfter(id);
                }}
              >
                <option value="">No prerequisite</option>
                {missing && (
                  <option value={after} disabled>
                    Task no longer available
                  </option>
                )}
                {choices.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.id.slice(0, 8)} · {t.title} ({t.status})
                  </option>
                ))}
              </Select>
            </Line>
          )}
          <div className="work-submit">
            {error && (
              <p className="work-error" role="alert">
                {error}
              </p>
            )}
            {full && (
              <p className="work-error" role="status">
                {mode === "workflow"
                  ? "A meeting report needs four free places in the queue."
                  : "The queue is full. Cancel a waiting task or wait for a place."}
              </p>
            )}
            <div className="work-actions">
              {speaker ? (
                <label className="work-speak">
                  <Switch id="task-speak" checked={speak} onChange={setSpeak} />{" "}
                  Speak status in Tasks
                </label>
              ) : (
                <button
                  type="button"
                  className="link"
                  onClick={() => navigate("Voice")}
                >
                  Set up spoken replies
                </button>
              )}
              <button
                className="button primary"
                disabled={!ready}
                type="submit"
              >
                <Icon name="send" size={16} />{" "}
                {mode === "workflow"
                  ? "Run workflow"
                  : shortcut
                    ? tasks[destination]
                    : "Send to Tasks"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
