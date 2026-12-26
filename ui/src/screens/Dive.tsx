import { useEffect, useRef, useState } from "react";
import { IconButton } from "../components/Controls";
import { Icon, type IconName } from "../components/Icon";
import {
  byteLength,
  hasChat,
  isReady,
  isRecording,
  localCommand,
  maxBytes,
  micState,
  nextStep,
  type DiveStep,
} from "../dive";
import type { DiveSnapshot } from "../ipc";
import { Pearl } from "../pearl/Pearl";
import type { AppState } from "../state";
import { Connect, DiveSettings } from "./DiveDialogs";
import { Feed } from "./DiveFeed";

type Dialog = "connect" | "settings" | undefined;
type Props = { state: AppState };
type ViewProps = Props & {
  session: DiveSnapshot;
  setDialog: (dialog: Dialog) => void;
  launch: () => void;
  opening: boolean;
};

const steps: Record<
  DiveStep,
  { label: string; icon?: IconName; op?: "continuous" | "retry" | "review" }
> = {
  launch: { label: "Open T3 Code", icon: "external" },
  connect: { label: "Connect T3" },
  reconnect: { label: "Reconnect", op: "retry" },
  reconnecting: { label: "Reconnecting…" },
  signin: { label: "Continue sign-in" },
  model: { label: "Choose a model" },
  listen: { label: "Start listening", icon: "mic", op: "continuous" },
  stop: { label: "Stop listening" },
  finish: { label: "Finish and check", icon: "check" },
  question: { label: "Open the question", icon: "external", op: "review" },
};
const examples = [
  "Open my latest T3 Code thread",
  "What’s open on my desktop?",
  "Draw a cat in Kleki",
];

/** What the screen says right now, in one title and one line. */
function words(
  session: DiveSnapshot,
  step: DiveStep,
  dictating: boolean,
  opening: boolean,
): [string, string] {
  const live = session.continuous;
  if (step === "finish")
    return ["Recording", "Say your message. You can check it before sending."];
  if (step === "question")
    return ["A question for you", "Answer it in T3 Code and Dive carries on."];
  if (session.paused)
    return ["Paused", "You’re dictating. Dive listens again when you’re done."];
  switch (session.phase) {
    case "working":
      return [
        "Working",
        live ? "I’m on it. You can keep talking." : "I’m on it.",
      ];
    case "thinking":
      return [
        "Thinking",
        live ? "One moment. You can keep talking." : "One moment.",
      ];
    case "error":
      return [
        "Something went wrong",
        live
          ? "Dive is still listening."
          : "The message below has the details.",
      ];
  }
  if (session.transcript && !live)
    return ["Check your words", "Change anything you like, then send."];
  switch (step) {
    case "launch":
      return opening
        ? ["Opening T3 Code", "This takes a few seconds."]
        : session.saved
          ? ["T3 Code is closed", "Open it and Dive reconnects by itself."]
          : ["Meet Dive", "It needs T3 Code to think and work. Open it first."];
    case "connect":
      return [
        "Meet Dive",
        "Talk, and it answers on screen or does the job. Connect T3 Code to begin.",
      ];
    case "reconnect":
      return ["Not connected", "Dive has your sign-in and can try it again."];
    case "reconnecting":
      return ["Reconnecting", "Using your saved sign-in."];
    case "signin":
      return [
        "Almost there",
        session.code === "replaced"
          ? "Your code is no longer on the clipboard. Copy it again."
          : "Approve Delulu in your browser to finish.",
      ];
    case "model":
      return ["You’re connected", "Choose the model that talks and works."];
  }
  if (live)
    return [
      session.phase === "done" ? "Done" : "Listening",
      "Just talk, then pause. You can close this window.",
    ];
  if (session.phase === "done") return ["Done", "Talk or type to go on."];
  if (dictating) return ["Ready", "Finish dictating first, then start here."];
  return [
    hasChat(session) ? "Ready" : "Ready to dive?",
    "Talk, then pause. Dive answers on screen or does the job.",
  ];
}

function Stage({ state, session, setDialog, launch, opening }: ViewProps) {
  const { act, pending, offline } = state.dive;
  const step = nextStep(session);
  const mic = micState(session);
  const locked = Boolean(pending || state.stopping || offline);
  const dictating =
    state.status?.phase === "recording" ||
    state.status?.phase === "transcribing";
  const writing =
    pending === "finish" || (session.phase === "thinking" && !session.busy);
  const [title, line] = writing
    ? ["Writing it down", "Your words appear below for you to check."]
    : words(session, step, dictating, opening);
  const primary = steps[step];
  const run = () => {
    if (step === "launch") launch();
    else if (step === "connect" || step === "signin" || step === "model")
      setDialog("connect");
    else if (step === "stop") void act({ op: "cancel" });
    else if (step === "finish") void act({ op: "finish" });
    else if (primary.op) void act({ op: primary.op });
  };
  // A second choice only where the first one may not be what you want.
  const second: { label: string; run: () => void } | undefined =
    step === "finish"
      ? { label: "Cancel", run: () => void act({ op: "cancel" }) }
      : step === "reconnecting"
        ? { label: "Cancel", run: () => void act({ op: "disconnect" }) }
        : step === "reconnect"
          ? { label: "Sign in again", run: () => setDialog("connect") }
          : step === "question" && session.continuous
            ? {
                label: "Stop listening",
                run: () => void act({ op: "cancel" }),
              }
            : undefined;
  return (
    <section className="well dive-well" aria-label="Dive">
      <div className="dive-depth" aria-hidden="true" />
      <div className="dive-stage">
        <div className="dive-orb">
          <Pearl
            mode={session.paused ? "dive-idle" : `dive-${session.phase}`}
            level={mic === "on" ? session.level : 0}
            label="Dive pearl"
          />
        </div>
        <div className="dive-voice">
          <h2>{title}</h2>
          <span className="visually-hidden" role="status">
            {mic === "off" ? title : `${title}. Mic ${mic}.`}
          </span>
          <p>{line}</p>
        </div>
        <div className="dive-controls">
          {(isReady(session) || mic !== "off") && (
            <span className={`dive-mic ${mic}`}>
              <Icon name={mic === "paused" ? "pause" : "mic"} size={15} />
              {`Mic ${mic}`}
            </span>
          )}
          {second && (
            <button
              className="button dive-second"
              disabled={!!pending}
              onClick={second.run}
            >
              {second.label}
            </button>
          )}
          <button
            className={
              step === "stop" ? "button dive-go stop" : "button dive-go"
            }
            disabled={
              locked ||
              writing ||
              step === "reconnecting" ||
              (step === "launch" && opening) ||
              (step === "listen" && dictating)
            }
            onClick={run}
          >
            {step === "stop" ? (
              <span className="voice-stop" aria-hidden="true" />
            ) : (
              primary.icon && <Icon name={primary.icon} />
            )}
            {step === "launch" && opening ? "Opening T3 Code…" : primary.label}
          </button>
        </div>
        {isReady(session) &&
          !hasChat(session) &&
          !isRecording(session) &&
          !session.transcript && (
            <div className="dive-examples" role="group" aria-label="Examples">
              {examples.map((text) => (
                <button
                  key={text}
                  disabled={locked}
                  onClick={() => void act({ op: "send", text, local: false })}
                >
                  {text}
                </button>
              ))}
            </div>
          )}
      </div>
    </section>
  );
}

/** The job at hand, next to the conversation, with the way to stop it. */
function Progress({ state, session }: Props & { session: DiveSnapshot }) {
  const { act, pending } = state.dive;
  const { question, waiting } = session;
  const text = question
    ? "Waiting for your answer in T3 Code"
    : session.note ||
      (session.phase === "thinking"
        ? "Thinking"
        : session.busy || session.phase === "working"
          ? "Working on it"
          : pending === "send"
            ? "Sending"
            : "");
  if (!text) return null;
  return (
    <div className={question ? "dive-progress question" : "dive-progress"}>
      <span className="dive-dots" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      <span className="dive-note">{text}</span>
      {waiting > 0 && (
        <span className="dive-waiting-count">{waiting} waiting</span>
      )}
      {session.busy && (
        <button
          className="button small"
          disabled={pending === "halt"}
          onClick={() => void act({ op: "halt" })}
        >
          <span className="voice-stop" aria-hidden="true" />
          {waiting > 0 ? "Stop all jobs" : "Stop this job"}
        </button>
      )}
    </div>
  );
}

function Problem({
  state,
  session,
  setDialog,
  launch,
}: Omit<ViewProps, "opening">) {
  const { act, error, offline, dismiss, pending } = state.dive;
  if (!error) return null;
  let fix: [string, () => void] | undefined;
  if (offline) fix = undefined;
  else if (!session.t3 && !session.connecting)
    fix = session.running
      ? undefined
      : ["Sign in by hand", () => setDialog("connect")];
  else if (/pearl/i.test(error) && !session.continuous && !isRecording(session))
    fix = ["Record once", () => void act({ op: "listen" })];
  else if (session.t3 && /\bT3\b/.test(error)) fix = ["Open T3 Code", launch];
  return (
    <div className="dive-error" role="alert">
      <Icon name="alert" size={17} />
      <p>{error}</p>
      {fix && (
        <button className="button small" disabled={!!pending} onClick={fix[1]}>
          {fix[0]}
        </button>
      )}
      {!offline && (
        <IconButton icon="close" label="Dismiss" size={15} onClick={dismiss} />
      )}
    </div>
  );
}

function Composer({ state, session }: Props & { session: DiveSnapshot }) {
  const { act, draft, setDraft, pending, offline } = state.dive;
  const box = useRef<HTMLTextAreaElement>(null);
  const local = !isReady(session);
  const text = draft.trim();
  const command = localCommand(text);
  const over = byteLength(text) > maxBytes;
  const recording = isRecording(session);
  const disabled =
    Boolean(offline || pending || state.stopping) ||
    recording ||
    !text ||
    over ||
    (local && !command);
  const send = () => {
    if (!disabled)
      void act({ op: "send", text: local ? command!.text : text, local });
  };
  const begin = (prefix: string) => {
    setDraft(prefix + draft.replace(/^(save draft|action items)\s*/i, ""));
    box.current?.focus();
  };
  // Grow with the text, up to the limit in CSS.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [draft]);
  return (
    <>
      {local && (
        <div className="dive-local">
          <span>Without T3 Code:</span>
          <button onClick={() => begin("Save draft ")}>Save draft</button>
          <button onClick={() => begin("Action items ")}>Action items</button>
          <button
            disabled={!!pending}
            onClick={() => void act({ op: "send", text: "status", local })}
          >
            Check status
          </button>
        </div>
      )}
      <div className="dive-composer">
        <textarea
          ref={box}
          aria-label="Message"
          aria-describedby={over ? "dive-over" : undefined}
          readOnly={recording}
          rows={1}
          placeholder={
            recording
              ? "Your words appear here…"
              : local
                ? "Save draft Call Alex tomorrow"
                : hasChat(session)
                  ? "Type a message"
                  : "Or type a message"
          }
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (
              e.key === "Enter" &&
              !e.shiftKey &&
              !e.nativeEvent.isComposing
            ) {
              e.preventDefault();
              send();
            }
          }}
        />
        <button className="button primary" disabled={disabled} onClick={send}>
          {local ? (command?.label ?? "Save") : "Send"}
          <Icon name={local ? "check" : "send"} size={16} />
        </button>
      </div>
      {over && (
        <p id="dive-over" className="dive-over" role="status">
          That’s too long to send. Shorten it a little.
        </p>
      )}
    </>
  );
}

export function Dive({ state }: Props) {
  const { snapshot, error, act, pending, draft } = state.dive;
  const [dialog, setDialog] = useState<Dialog>();
  const [offline, setLocal] = useState(false);
  const [opening, setOpening] = useState(false);
  const running = snapshot?.running;
  useEffect(() => {
    if (running) setOpening(false);
    if (!opening) return;
    const timer = setTimeout(() => setOpening(false), 20_000);
    return () => clearTimeout(timer);
  }, [opening, running]);
  if (!snapshot)
    return (
      <div className="screen work dive">
        <header className="screen-head">
          <h1>Dive</h1>
        </header>
        <p role="status">{error || "Opening Dive…"}</p>
      </div>
    );
  // Once an error is dismissed, the screen is calm again.
  const session: DiveSnapshot =
    snapshot.phase === "error" && !error
      ? { ...snapshot, phase: snapshot.continuous ? "listening" : "idle" }
      : snapshot;
  const launch = async () => {
    setOpening(!session.running);
    const next = await act({ op: "launch" });
    if (!next || next.error) setOpening(false);
  };
  const chat = hasChat(session);
  const ready = isReady(session);
  const composing = ready || chat || offline || !!draft || isRecording(session);
  const view: ViewProps = {
    state,
    session,
    setDialog,
    launch: () => void launch(),
    opening,
  };
  return (
    <div className="screen work dive">
      <header className="screen-head">
        <h1>Dive</h1>
        {chat &&
          !session.continuous &&
          !session.busy &&
          !isRecording(session) && (
            <button
              className="button small"
              disabled={Boolean(pending || state.stopping)}
              onClick={() => void act({ op: "forget" })}
            >
              <Icon name="plus" size={16} />
              New chat
            </button>
          )}
        {session.active && (
          <button
            className="button small"
            disabled={Boolean(pending || state.stopping)}
            data-tip="Clears this screen and hides the pearl"
            onClick={() => void act({ op: "end" })}
          >
            <Icon name="power" size={16} />
            End Dive
          </button>
        )}
        <button className="button small" onClick={() => setDialog("settings")}>
          <Icon name="settings" size={16} />
          Dive settings
        </button>
      </header>
      <div className={chat ? "dive-layout chat" : "dive-layout"}>
        <Stage {...view} />
        {chat && (
          <Feed session={session} copy={(text) => void state.copy(text)} />
        )}
        <div className="dive-foot">
          <Progress state={state} session={session} />
          {!dialog && <Problem {...view} />}
          {composing ? (
            <Composer state={state} session={session} />
          ) : (
            <button className="dive-without" onClick={() => setLocal(true)}>
              Use drafts and action items without T3 Code
            </button>
          )}
        </div>
      </div>
      {dialog === "connect" && (
        <Connect {...view} close={() => setDialog(undefined)} />
      )}
      {dialog === "settings" && (
        <DiveSettings
          state={state}
          session={session}
          close={() => setDialog(undefined)}
          connect={() => setDialog("connect")}
        />
      )}
    </div>
  );
}
