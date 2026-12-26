import { useEffect, useRef, useState, type ReactNode } from "react";
import { IconButton, Segmented, Tag } from "../components/Controls";
import { Icon, type IconName } from "../components/Icon";
import {
  byteLength,
  checklist,
  currentApproval,
  localCommand,
  maxBytes,
  type Approval,
} from "../dive";
import type { DiveSnapshot, DiveTarget } from "../ipc";
import { Pearl } from "../pearl/Pearl";
import type { AppState } from "../state";

type Props = { state: AppState };
type SessionProps = Props & { session: DiveSnapshot };

const titles: Record<DiveSnapshot["phase"], string> = {
  off: "Ready to dive?",
  idle: "Ready",
  listening: "Listening",
  thinking: "Thinking",
  speaking: "Speaking",
  attention: "Your turn",
  done: "Done",
  error: "Needs attention",
};
const actions = {
  start: { icon: "power", label: "Start Dive" },
  listen: { icon: "mic", label: "Record" },
  finish: { icon: "check", label: "Finish & review" },
  silence: { icon: "volume", label: "Stop speaking" },
} as const satisfies Record<string, { icon: IconName; label: string }>;

function Stage({ state, session }: SessionProps) {
  const { act, pending, offline } = state.dive;
  const { active, phase, overlay, speak, captions } = session;
  const locked = Boolean(pending || state.stopping || offline);
  const recording = phase === "listening";
  const dictating =
    state.status?.phase === "recording" ||
    state.status?.phase === "transcribing";
  const action = !active
    ? "start"
    : recording
      ? "finish"
      : phase === "speaking"
        ? "silence"
        : "listen";
  return (
    <section className="well dive-well" aria-label="Dive session">
      <div className="dive-depth" aria-hidden="true" />
      <div className="dive-orb">
        <Pearl
          mode={`dive-${phase}`}
          level={session.level}
          label="Dive pearl"
        />
      </div>
      <div className="dive-voice">
        <h2 role="status">
          {pending === "finish" ? "Transcribing" : titles[phase]}
        </h2>
        <p>
          {!active
            ? "Start with your microphone off. You choose when to speak."
            : recording
              ? "Transcribe on this device, then review your words."
              : dictating
                ? "Dictation has the microphone."
                : overlay
                  ? "Pearl on desktop"
                  : "Pearl in this window only"}
        </p>
        <div className="work-actions">
          <button
            className="button"
            disabled={locked || (action === "listen" && dictating)}
            onClick={() => void act({ op: action })}
          >
            <Icon name={actions[action].icon} />
            {actions[action].label}
          </button>
          {recording && (
            <button
              className="button"
              disabled={Boolean(pending)}
              onClick={() => void act({ op: "cancel" })}
            >
              Cancel
            </button>
          )}
        </div>
      </div>
      <div className="dive-preferences">
        {(["speak", "captions"] as const).map((field) => (
          <label key={field}>
            <Icon name={field === "speak" ? "volume" : "assistant"} size={17} />
            {field === "speak" ? "Speak replies" : "Desktop captions"}
            <input
              className="switch"
              type="checkbox"
              role="switch"
              disabled={locked || recording}
              checked={session[field]}
              onChange={(e) =>
                void act({
                  op: "options",
                  speak,
                  captions,
                  [field]: e.target.checked,
                })
              }
            />
          </label>
        ))}
      </div>
    </section>
  );
}

function Modal({
  title,
  children,
  close,
}: {
  title: string;
  children: ReactNode;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const node = dialog.current!;
    node.showModal();
    return () => node.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="dive-dialog"
      aria-label={title}
      onCancel={close}
    >
      <div className="dive-bar">
        <h2>{title}</h2>
        <IconButton label="Close" icon="close" onClick={close} />
      </div>
      {children}
    </dialog>
  );
}

function Connection({
  session,
  state,
  close,
}: SessionProps & { close: () => void }) {
  const { endpoint, t3, connecting, busy, companionBusy } = session;
  const { act, pending, error } = state.dive;
  const [url, setUrl] = useState(endpoint);
  const locked = Boolean(pending || state.stopping || busy || companionBusy);
  return (
    <Modal title={t3 ? "T3 connection" : "Connect T3"} close={close}>
      {t3 || connecting ? (
        <>
          <p role="status">
            {t3
              ? "Connected for this app session"
              : "Approve Delulu in your browser to continue."}
          </p>
          {endpoint && <code>{endpoint}</code>}
          {t3 && (
            <>
              <p>
                Each destination uses its own non-project thread. You can resume
                both after ending Dive. Detaching keeps their history in T3.
              </p>
              {(["main", "companion"] as const).map(
                (key) =>
                  session[key] && (
                    <div className="dive-thread" key={key}>
                      <b>{key === "main" ? "Main" : "Companion"}</b>
                      <code>{session[key]}</code>
                      <IconButton
                        icon="copy"
                        label={`Copy ${key} thread ID`}
                        onClick={() => void state.copy(session[key]!)}
                      />
                    </div>
                  ),
              )}
              {(busy || companionBusy) && (
                <p>End Dive or wait for T3 to finish before disconnecting.</p>
              )}
            </>
          )}
          <div className="work-actions">
            {(session.main || session.companion) && (
              <button
                className="button"
                disabled={locked}
                onClick={() => void act({ op: "forget" })}
              >
                Detach threads
              </button>
            )}
            <button
              className="button"
              disabled={locked}
              onClick={async () => {
                const result = await act({ op: "disconnect" });
                if (result && !result.t3 && !result.connecting) close();
              }}
            >
              {connecting ? "Cancel connection" : "Disconnect"}
            </button>
          </div>
        </>
      ) : (
        <>
          <p>
            Copy your local MCP address from T3’s Sharing &amp; access settings
            or run <code>t3 mcp url</code>. Use the address on this computer.
          </p>
          <label>
            Local MCP address
            <input
              type="url"
              spellCheck={false}
              value={url}
              placeholder="http://127.0.0.1:PORT/mcp"
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          <p>
            Approve access in your browser. Credentials stay in memory until you
            disconnect or quit Delulu. You review each message before sharing it
            with T3 and its provider.
          </p>
          <div className="work-actions">
            <button className="button" onClick={close}>
              Stay local
            </button>
            <button
              className="button primary"
              disabled={!url.trim() || locked}
              onClick={() => void act({ op: "connect", url: url.trim() })}
            >
              Open approval <Icon name="external" size={16} />
            </button>
          </div>
        </>
      )}
      {error && (
        <p className="work-error" role="alert">
          {error}
        </p>
      )}
    </Modal>
  );
}

function Reply({
  label,
  text,
  state,
  companion,
}: Props & { label: string; text: string; companion?: boolean }) {
  const entry = useRef<HTMLDivElement>(null);
  const items = companion && checklist(text);
  useEffect(() => {
    entry.current?.scrollIntoView({ block: "start" });
  }, [text]);
  return (
    <div className="dive-entry" ref={entry}>
      <div className="dive-bar">
        <b>{label}</b>
        <IconButton
          icon="copy"
          label={`Copy ${label} reply`}
          size={15}
          onClick={() => void state.copy(text)}
        />
      </div>
      {items ? (
        <div
          className="dive-checklist"
          key={text}
          role="group"
          aria-label="Companion checklist"
        >
          {items.map((item, index) =>
            item.checked === undefined ? (
              <p key={index}>{item.text}</p>
            ) : (
              <label key={index}>
                <input type="checkbox" defaultChecked={item.checked} />
                <span>{item.text}</span>
              </label>
            ),
          )}
          <small>Check marks stay in this view.</small>
        </div>
      ) : (
        <p>{text}</p>
      )}
    </div>
  );
}

function Activity({ session, state }: SessionProps) {
  const {
    active,
    asked,
    reply,
    mainReply,
    companionReply,
    busy,
    companionBusy,
    card,
    mainApproval,
    companionApproval,
  } = session;
  const { act, pending, offline } = state.dive;
  const result = useRef<HTMLElement>(null);
  useEffect(() => {
    result.current?.scrollIntoView({ block: "nearest" });
  }, [card?.title, reply]);
  return (
    <>
      <div className="dive-bar">
        <h2>Activity</h2>
        <button
          className="button small"
          onClick={() => void act({ op: "check" })}
          disabled={
            !active ||
            Boolean(offline || pending || state.stopping) ||
            session.phase === "listening"
          }
        >
          <Icon name="tasks" size={16} />
          Check tasks
        </button>
      </div>
      {(mainApproval || companionApproval) && (
        <p className="dive-approval" role="status">
          {mainApproval && companionApproval
            ? "Both threads need your approval."
            : mainApproval
              ? "T3 Main needs your approval."
              : "Companion needs your approval."}{" "}
          Open T3 to review.
        </p>
      )}
      <div className="dive-feed" role="log" aria-label="Latest activity">
        {!asked &&
          !reply &&
          !mainReply &&
          !companionReply &&
          !card &&
          !busy &&
          !companionBusy && (
            <div className="dive-intro">
              <h3>
                {active
                  ? "What’s on your mind?"
                  : "Talk or type to your pearl."}
              </h3>
              <p>
                Save a draft, pull action items from notes or check your tasks
                on this device.
              </p>
              <p>
                {session.t3
                  ? "Choose T3 Main for a job or ask Companion a question while it runs."
                  : "Connect T3 for longer jobs and a separate chat while they run."}
              </p>
            </div>
          )}
        {asked && (
          <div className="dive-entry">
            <b>Your latest message</b>
            <p>{asked}</p>
          </div>
        )}
        {reply && <Reply state={state} label="Delulu" text={reply} />}
        {card && (
          <section className="dive-card" ref={result}>
            <div className="dive-bar">
              <h3>{card.title}</h3>
              <button
                className="button quiet small"
                onClick={() => state.navigate("Tasks")}
              >
                Open Tasks <Icon name="chevron" size={14} />
              </button>
            </div>
            <dl>
              {card.rows.map(({ label, value }, i) => (
                <div key={i}>
                  <dt>{label}</dt>
                  <dd>{value}</dd>
                </div>
              ))}
            </dl>
          </section>
        )}
        {mainReply && <Reply state={state} label="T3 Main" text={mainReply} />}
        {busy && !mainApproval && (
          <p className="dive-wait">T3 Main is working.</p>
        )}
        {companionReply && (
          <Reply
            companion
            state={state}
            label="Companion"
            text={companionReply}
          />
        )}
        {companionBusy && !companionApproval && (
          <p className="dive-wait">Companion is working.</p>
        )}
      </div>
    </>
  );
}

function Composer({ state, session }: SessionProps) {
  const { act, draft, setDraft, pending, error, offline } = state.dive;
  const [target, setTarget] = useState<DiveTarget>("local");
  const [approval, setApproval] = useState<Approval>();
  const input = useRef<HTMLTextAreaElement>(null);
  const locked =
    !session.active ||
    Boolean(pending || state.stopping || offline) ||
    session.phase === "listening";
  const local = target === "local";
  const command = localCommand(draft);
  const busy =
    target === "main"
      ? session.busy
      : target === "companion" && session.companionBusy;
  const text = draft.trim();
  const over = byteLength(text) > maxBytes;
  useEffect(() => {
    if (!session.t3 || !session.active) setTarget("local");
    if (approval && (!currentApproval(approval, session, draft) || locked))
      setApproval(undefined);
  }, [session, approval, draft, locked]);
  function review() {
    if (target === "local") {
      if (command) void act({ op: "send", target, text: command.text });
    } else {
      setApproval({
        target,
        text,
        thread: session[target],
        endpoint: session.endpoint,
      });
    }
  }
  return (
    <section className="dive-composer" aria-label="Compose a request">
      {error && (
        <p role="alert" className="work-error">
          {error}
        </p>
      )}
      {session.t3 ? (
        <Segmented<DiveTarget>
          name="destination"
          label="Send to"
          disabled={locked}
          value={target}
          onChange={setTarget}
          options={[
            { value: "local", label: "Local" },
            { value: "main", label: "T3 Main" },
            { value: "companion", label: "Companion" },
          ]}
        />
      ) : (
        <b className="feature-label">
          <Icon name="lock" size={16} />
          On this device
        </b>
      )}
      <textarea
        ref={input}
        aria-label="Dive message"
        aria-describedby="dive-help"
        disabled={locked}
        rows={3}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        placeholder={
          !session.active
            ? "Start Dive to write a message…"
            : session.phase === "listening"
              ? "Finish recording to review your words…"
              : local
                ? "Save draft Call Alex tomorrow…"
                : target === "main"
                  ? "Give T3 a job…"
                  : "Ask a question while Main works…"
        }
      />
      <p id="dive-help">
        {over
          ? "Shorten this message to 6,000 bytes or less."
          : local
            ? "Start with “save draft” or “action items”, or type “status”."
            : busy
              ? "This thread is working. Choose another destination or wait."
              : target === "main"
                ? "T3 Main can use tools. Review the message before sending."
                : "A separate T3 thread receives your question, Main’s status and local task counts."}
      </p>
      <div className="work-actions">
        {local &&
          !command &&
          ["Save draft", "Action items"].map((prefix) => (
            <button
              className="button quiet small"
              key={prefix}
              disabled={locked}
              onClick={() => {
                const content = /^(save draft|action items)$/i.test(text)
                  ? ""
                  : draft;
                setDraft(prefix + " " + content);
                input.current?.focus();
              }}
            >
              <Icon name="plus" size={14} /> {prefix}
            </button>
          ))}
        <button
          className="button primary small"
          disabled={
            locked || !text || busy || over || (local ? !command : !session.t3)
          }
          onClick={review}
        >
          {local ? (command?.label ?? "Run locally") : "Review"}{" "}
          <Icon name={local ? "send" : "chevron"} size={16} />
        </button>
      </div>
      {approval && currentApproval(approval, session, draft) && (
        <Modal
          title={
            approval.target === "main"
              ? "Send a job to T3 Main?"
              : "Ask T3 Companion?"
          }
          close={() => setApproval(undefined)}
        >
          <p>
            {approval.target === "main"
              ? "T3 and its provider receive this text in your Main thread and can use tools to carry out the job."
              : "This shares your question, Main’s status and local task counts with T3 and its provider in a separate supervised thread. Companion may still use tools."}
          </p>
          <p>
            Handle any approval prompts in T3.{" "}
            {approval.thread
              ? "This continues your existing thread."
              : "This creates a non-project thread."}
          </p>
          <blockquote>{approval.text}</blockquote>
          <div className="work-actions">
            <button className="button" onClick={() => setApproval(undefined)}>
              Edit
            </button>
            <button
              className="button primary"
              disabled={locked}
              onClick={() => {
                setApproval(undefined);
                void act({
                  op: "send",
                  target: approval.target,
                  text: approval.text,
                });
              }}
            >
              <Icon name="send" size={16} />
              {approval.target === "main"
                ? "Send to T3 Main"
                : "Send to T3 Companion"}
            </button>
          </div>
        </Modal>
      )}
    </section>
  );
}

export function Dive({ state }: Props) {
  const { snapshot: session, error, act, pending } = state.dive;
  const [connection, setConnection] = useState(false);
  return (
    <div className="screen work dive">
      <header className="screen-head">
        <h1>Dive</h1>
        {session && (
          <>
            {session.t3 && <Tag tone="ok">T3 connected</Tag>}
            <button
              className="button small"
              disabled={session.phase === "listening"}
              onClick={() => setConnection(true)}
            >
              <Icon name={session.t3 ? "settings" : "plus"} size={16} />
              {session.t3
                ? "Manage T3"
                : session.connecting
                  ? "Awaiting approval"
                  : "Connect T3"}
            </button>
            {session.active && (
              <button
                className="button small"
                disabled={Boolean(pending || state.stopping)}
                data-tip="End the session and interrupt its T3 threads"
                onClick={() => void act({ op: "end" })}
              >
                <span className="voice-stop" aria-hidden="true" /> End Dive
              </button>
            )}
          </>
        )}
      </header>
      {session ? (
        <div className="dive-layout">
          <Stage session={session} state={state} />
          <section className="glass-card dive-conversation">
            <Activity session={session} state={state} />
            <Composer session={session} state={state} />
          </section>
          {connection && (
            <Connection
              state={state}
              session={session}
              close={() => setConnection(false)}
            />
          )}
        </div>
      ) : (
        <p role="status">{error || "Opening Dive…"}</p>
      )}
    </div>
  );
}
