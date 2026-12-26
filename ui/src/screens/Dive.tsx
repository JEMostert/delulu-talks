import { useEffect, useRef, useState, type ReactNode } from "react";
import { IconButton } from "../components/Controls";
import { Icon, type IconName } from "../components/Icon";
import { byteLength, checklist, localCommand, maxBytes } from "../dive";
import type {
  DiveSnapshot,
  DiveProfile,
  DiveProvider,
  DiveChoice,
  DiveCard,
} from "../ipc";
import { Pearl } from "../pearl/Pearl";
import type { AppState } from "../state";

type Props = { state: AppState };
type SessionProps = Props & { session: DiveSnapshot };

const titles: Record<DiveSnapshot["phase"], string> = {
  off: "Ready to dive?",
  idle: "Ready",
  listening: "Listening",
  thinking: "Thinking",
  working: "Working",
  attention: "Your turn",
  done: "Done",
  error: "Needs attention",
};
const actions = {
  start: { icon: "power", label: "Start Dive" },
  listen: { icon: "mic", label: "Record" },
  continuous: { icon: "mic", label: "Start listening" },
  cancel: { icon: "close", label: "Stop listening" },
  finish: { icon: "check", label: "Finish & review" },
} as const satisfies Record<string, { icon: IconName; label: string }>;

function Stage({ state, session }: SessionProps) {
  const { act, pending, offline } = state.dive;
  const { active, phase, overlay, captions } = session;
  const locked = Boolean(pending || state.stopping || offline);
  const live = session.continuous;
  const recording = phase === "listening" && !live;
  const ready = !!session.profile && session.t3;
  const dictating =
    state.status?.phase === "recording" ||
    state.status?.phase === "transcribing";
  const action = !active
    ? "start"
    : live
      ? "cancel"
      : recording
        ? "finish"
        : ready && overlay
          ? "continuous"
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
            : live
              ? "Mic on · Pause to send each thought. Listening continues with this window closed."
              : recording
                ? "Transcribe on this device, then review your words."
                : dictating
                  ? "Dictation has the microphone."
                  : ready && overlay
                    ? "After each pause, text goes to T3 and may trigger actions."
                    : overlay
                      ? "Pearl on desktop"
                      : "Pearl in this window only"}
        </p>
        <div className="work-actions">
          <button
            className="button"
            disabled={
              locked ||
              ((action === "listen" || action === "continuous") && dictating)
            }
            onClick={() => void act({ op: action })}
          >
            <Icon name={actions[action].icon} />
            {actions[action].label}
          </button>
          {action === "continuous" && (
            <button
              className="button"
              disabled={locked || dictating}
              onClick={() => void act({ op: "listen" })}
            >
              Record once
            </button>
          )}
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
        <label>
          <Icon name="assistant" size={17} />
          Show replies under the pearl
          <input
            className="switch"
            type="checkbox"
            role="switch"
            disabled={locked || recording}
            checked={captions}
            onChange={(e) =>
              void act({ op: "options", captions: e.target.checked })
            }
          />
        </label>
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
          aria-label="Checklist"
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

function ModelPicker({
  label,
  providers,
  value,
  onChange,
}: {
  label: string;
  providers: DiveProvider[];
  value: DiveChoice;
  onChange: (choice: DiveChoice) => void;
}) {
  const key = (instance: string, model: string) =>
    JSON.stringify([instance, model]);
  const effort = providers
    .find((p) => p.id === value.instance)
    ?.models.find((m) => m.id === value.model)?.effort;
  return (
    <div className="dive-picker">
      <label>
        {label}
        <select
          value={value.model ? key(value.instance, value.model) : ""}
          onChange={(event) => {
            if (!event.target.value) return;
            const [instance, model] = JSON.parse(event.target.value);
            onChange({ instance, model, options: {} });
          }}
        >
          <option value="" disabled>
            Choose a model
          </option>
          {providers.map((p) => (
            <optgroup key={p.id} label={p.name}>
              {p.models.map((m) => (
                <option key={m.id} value={key(p.id, m.id)}>
                  {p.name} · {m.label}
                </option>
              ))}
            </optgroup>
          ))}
        </select>
      </label>
      {effort && effort.values.length > 0 && (
        <label>
          Effort
          <select
            aria-label={label + " effort"}
            value={value.options[effort.id] ?? ""}
            onChange={(e) =>
              onChange({
                ...value,
                options: e.target.value ? { [effort.id]: e.target.value } : {},
              })
            }
          >
            <option value="">Default</option>
            {effort.values.map((v) => (
              <option key={v}>{v}</option>
            ))}
          </select>
        </label>
      )}
    </div>
  );
}

function Choices({
  session,
  state,
  close,
}: SessionProps & { close: () => void }) {
  const { act, pending } = state.dive;
  const empty = { instance: "", model: "", options: {} };
  const [profile, set] = useState<DiveProfile>(
    session.profile ?? {
      conversation: empty,
      action: empty,
      automatic: false,
      pauseMs: 1200,
    },
  );
  const locked = Boolean(
    pending ||
    session.continuous ||
    session.companionBusy ||
    session.busy ||
    state.stopping,
  );
  return (
    <>
      <p>
        <strong>
          {session.remembered
            ? "Sign-in saved in your keyring."
            : "Signed in for this session only."}
        </strong>{" "}
        Conversation turns your words into short cards. Actions uses tools. Both
        send text to your T3 providers.
      </p>
      <ModelPicker
        label="Conversation"
        providers={session.providers}
        value={profile.conversation}
        onChange={(conversation) => set({ ...profile, conversation })}
      />
      <ModelPicker
        label="Actions"
        providers={session.providers}
        value={profile.action}
        onChange={(action) => set({ ...profile, action })}
      />
      <div className="dive-picker">
        <label>
          Act on requests
          <select
            value={profile.automatic ? "auto" : "ask"}
            onChange={(e) =>
              set({ ...profile, automatic: e.target.value === "auto" })
            }
          >
            <option value="ask">With T3 approvals</option>
            <option value="auto" disabled={!session.allowAutomatic}>
              Automatic{session.allowAutomatic ? "" : " · requires Auto"}
            </option>
          </select>
        </label>
        <label>
          Pause to send
          <select
            value={profile.pauseMs}
            onChange={(e) =>
              set({ ...profile, pauseMs: Number(e.target.value) })
            }
          >
            {[800, 1200, 1800, 2500, 3000].map((t) => (
              <option key={t} value={t}>
                {t / 1000} s
              </option>
            ))}
          </select>
        </label>
      </div>
      {profile.automatic && (
        <p className="dive-approval">
          Automatic mode lets T3 run tools and change your computer without
          asking each time. Nearby voices can trigger actions.
        </p>
      )}
      <p>
        {locked
          ? "Stop listening and wait for Delulu to finish before changing settings."
          : "Changing models or permissions starts a new conversation. T3 keeps previous chats."}
      </p>
      <div className="work-actions">
        <button
          className="button small"
          disabled={locked}
          onClick={async () => {
            if (await act({ op: "disconnect" })) close();
          }}
        >
          Disconnect
        </button>
        <button
          className="button small primary"
          disabled={
            locked || !profile.conversation.model || !profile.action.model
          }
          onClick={async () => {
            if (await act({ op: "configure", profile })) close();
          }}
        >
          Save choices
        </button>
      </div>
    </>
  );
}

function Connection({
  session,
  state,
  close,
}: SessionProps & { close: () => void }) {
  const { act, pending, error } = state.dive;
  const [manual, setManual] = useState(false);
  const [address, setAddress] = useState<string>();
  const [remember, setRemember] = useState(true);
  const assisted = session.assisted && !manual;
  const url = assisted
    ? session.endpoint
    : (address ?? session.endpoint).trim();
  const canSave = session.keyring && url === session.endpoint;
  const instructions = (
    <ol className="dive-steps">
      <li>
        Paste the one-time code into <strong>Sign-in code</strong> in your
        browser.
      </li>
      <li>
        Choose <strong>Supervised</strong> to review actions or{" "}
        <strong>Auto</strong> for automatic actions. Approve Delulu.
      </li>
      <li>Return here to choose your two models.</li>
    </ol>
  );
  return (
    <Modal title={session.t3 ? "Dive models" : "Connect T3 Code"} close={close}>
      {session.t3 ? (
        <Choices session={session} state={state} close={close} />
      ) : session.connecting ? (
        <>
          <p role="status">
            {session.restoring
              ? "Restoring your saved sign-in…"
              : session.approvalSeconds != null
                ? `Waiting for T3 approval · ${Math.floor(session.approvalSeconds / 60)}:${String(session.approvalSeconds % 60).padStart(2, "0")} left`
                : "Opening T3 Code…"}
          </p>
          {!session.restoring && instructions}
          <button
            className="button"
            onClick={() => void act({ op: "disconnect" })}
          >
            Cancel connection
          </button>
        </>
      ) : (
        <>
          {session.remembered && (
            <button
              className="button"
              onClick={() => void act({ op: "retry" })}
            >
              Retry saved sign-in
            </button>
          )}
          {assisted ? (
            <p>
              <strong>T3 Code detected.</strong> Delulu will replace your
              clipboard with a private five-minute code.
            </p>
          ) : (
            <>
              {!session.endpoint && (
                <p role="status">
                  Open T3 Code on this computer to connect automatically.
                </p>
              )}
              <label>
                Local MCP address
                <input
                  type="url"
                  spellCheck={false}
                  value={address ?? session.endpoint}
                  placeholder="http://127.0.0.1:PORT/mcp"
                  onChange={(e) => setAddress(e.target.value)}
                />
              </label>
              <p>
                Use a local address. Relay and pairing links won’t work here.
                Get a fresh code with <code>t3 auth pairing create</code> on
                this computer. Copy just the code.
              </p>
            </>
          )}
          {instructions}
          {assisted && (
            <p>
              Read only can’t start chats. Full access needs a different code.
            </p>
          )}
          {canSave ? (
            <label className="dive-remember">
              Remember sign-in in my keyring
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={remember}
                onChange={(e) => setRemember(e.target.checked)}
              />
            </label>
          ) : (
            <p>Sign-in lasts until you quit Delulu.</p>
          )}
          <div className="work-actions">
            {session.assisted && (
              <button
                className="button small"
                onClick={() => setManual(!manual)}
              >
                {manual ? "Use detected T3" : "Manual sign-in"}
              </button>
            )}
            <button
              className="button primary"
              disabled={!url || !!pending}
              onClick={() =>
                void act({
                  op: "connect",
                  url,
                  assisted,
                  remember: canSave && remember,
                })
              }
            >
              {assisted ? "Copy code & open T3" : "Open approval"}{" "}
              <Icon name="external" size={16} />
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

function Artifact({ card }: { card: DiveCard }) {
  const max = Math.max(1, ...card.bars.map((b) => b[1]));
  return (
    <section className="dive-card">
      {card.title && <h3>{card.title}</h3>}
      {card.text && <p>{card.text}</p>}
      {card.items.length > 0 && (
        <ul>
          {card.items.map((item, i) => (
            <li key={i}>{item}</li>
          ))}
        </ul>
      )}
      <dl>
        {card.rows.map(([label, value], i) => (
          <div key={i}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {card.bars.map(([name, value], i) => (
        <div className="dive-plot" key={i}>
          <span>{name}</span>
          <meter min={0} max={max} value={value} aria-label={name} />
          <b>{value}</b>
        </div>
      ))}
    </section>
  );
}

function Conversation({ session, state }: SessionProps) {
  const { act, draft, setDraft, pending, error, offline } = state.dive;
  const {
    active,
    profile,
    t3,
    continuous,
    phase,
    messages,
    reply,
    asked,
    card,
  } = session;
  const feed = useRef<HTMLDivElement>(null);
  const local = !t3 || !profile;
  const text = draft.trim();
  const command = localCommand(text);
  const locked =
    !active ||
    Boolean(offline || pending || state.stopping) ||
    (phase === "listening" && !continuous);
  const over = byteLength(text) > maxBytes;
  const disabled = locked || !text || over || (local && !command);
  const send = () => {
    if (!disabled)
      void act({ op: "send", text: local ? command!.text : text, local });
  };
  useEffect(() => {
    const el = feed.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages.length, messages.at(-1)?.text, reply]);
  return (
    <section className="glass-card dive-conversation">
      <div className="dive-bar">
        <h2>Conversation</h2>
        {(session.main || session.companion) && (
          <button
            className="button small quiet"
            disabled={
              !!pending ||
              continuous ||
              session.busy ||
              session.companionBusy ||
              phase === "listening"
            }
            onClick={() => void act({ op: "forget" })}
          >
            New chat
          </button>
        )}
      </div>
      {(session.mainApproval || session.companionApproval) && (
        <p className="dive-approval" role="status">
          I need your approval in T3 Code to continue.
        </p>
      )}
      <div className="dive-feed" role="log" ref={feed}>
        {!messages.length && !reply && (
          <div className="dive-intro">
            <h3>
              {local
                ? t3
                  ? "Choose your models"
                  : "What can I help with?"
                : "Where shall we start?"}
            </h3>
            <p>
              {local
                ? t3
                  ? "Choose who handles conversation and actions in Dive models."
                  : "Connect T3 to ask questions, open apps or find a thread. You can also save drafts and extract action items locally."
                : "Try “Open my Niri computer thread in T3 Code.” Or ask a question while I work."}
            </p>
            {!local && (
              <p>
                Live listening sends speech after {profile.pauseMs / 1000}{" "}
                seconds of quiet. Nearby voices may be picked up. Replies appear
                silently on screen.
              </p>
            )}
          </div>
        )}
        {messages.map((m, i) => (
          <div className="dive-turn" key={i}>
            <Reply
              state={state}
              companion={!m.user}
              label={m.user ? "You" : "Delulu"}
              text={m.text}
            />
            {m.card && <Artifact card={m.card} />}
          </div>
        ))}
        {asked && <Reply state={state} label="You" text={asked} />}
        {reply && <Reply state={state} label="Delulu" text={reply} />}
        {card && (
          <section className="dive-card">
            <h3>{card.title}</h3>
            <dl>
              {card.rows.map((r, i) => (
                <div key={i}>
                  <dt>{r.label}</dt>
                  <dd>{r.value}</dd>
                </div>
              ))}
            </dl>
          </section>
        )}
      </div>
      <section className="dive-composer">
        {error && (
          <p role="alert" className="work-error">
            {error}
          </p>
        )}
        <textarea
          aria-label="Dive message"
          disabled={locked}
          rows={2}
          placeholder={
            !active
              ? "Start Dive to write a message…"
              : local
                ? "Save draft Call Alex tomorrow…"
                : "Ask Delulu…"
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
        <div className="dive-bar">
          <p>
            {over
              ? "Shorten this message to 6,000 bytes."
              : local
                ? "Try “save draft” or “action items” followed by text."
                : profile.automatic
                  ? "T3 · Automatic actions"
                  : "T3 · With approvals"}
          </p>
          <button
            className="button primary small"
            disabled={disabled}
            onClick={send}
          >
            {local ? (command?.label ?? "Run locally") : "Send"}
            <Icon name="send" size={16} />
          </button>
        </div>
      </section>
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
            <button
              className="button small"
              disabled={session.phase === "listening" && !session.continuous}
              onClick={() => setConnection(true)}
            >
              <Icon name={session.t3 ? "settings" : "plus"} size={16} />
              {session.t3
                ? "Dive models"
                : session.connecting
                  ? session.restoring
                    ? "Reconnecting"
                    : "Awaiting approval"
                  : "Connect T3"}
            </button>
            {session.active && (
              <button
                className="button small"
                disabled={Boolean(pending || state.stopping)}
                onClick={() => void act({ op: "end" })}
              >
                <span className="voice-stop" aria-hidden="true" />
                End Dive
              </button>
            )}
          </>
        )}
      </header>
      {session ? (
        <div className="dive-layout">
          <Stage state={state} session={session} />
          <Conversation state={state} session={session} />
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
