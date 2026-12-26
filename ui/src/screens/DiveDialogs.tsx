import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { IconButton, Select, Switch } from "../components/Controls";
import { Icon } from "../components/Icon";
import {
  countdown,
  emptyChoice,
  findModel,
  hasChat,
  isRecording,
  pickModel,
} from "../dive";
import type { DiveChoice, DiveProfile, DiveSnapshot } from "../ipc";
import type { AppState } from "../state";

type DialogProps = {
  state: AppState;
  session: DiveSnapshot;
  close: () => void;
};
const manualCode =
  "t3 auth pairing create --scope orchestration:read --scope orchestration:operate --scope settings:write --scope source-control:write --ttl 5m";

/** `step` names the content, so focus follows when it changes by itself. */
function Modal({
  title,
  step,
  children,
  close,
}: {
  title: string;
  step?: string;
  children: ReactNode;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const node = dialog.current!;
    const before = document.activeElement;
    node.showModal();
    return () => {
      node.close();
      if (before instanceof HTMLElement) before.focus();
    };
  }, []);
  useEffect(() => heading.current?.focus(), [step]);
  return (
    <dialog
      ref={dialog}
      className="dive-dialog"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <div className="dive-bar">
        <h2 ref={heading} tabIndex={-1}>
          {title}
        </h2>
        <IconButton label="Close" icon="close" onClick={close} />
      </div>
      {children}
    </dialog>
  );
}

function Problem({ state }: { state: AppState }) {
  const { error, dismiss, offline } = state.dive;
  return error ? (
    <div className="dive-error" role="alert">
      <Icon name="alert" size={17} />
      <p>{error}</p>
      {!offline && (
        <IconButton icon="close" label="Dismiss" size={15} onClick={dismiss} />
      )}
    </div>
  ) : null;
}

const steps = (
  <ol className="dive-steps">
    <li>
      Press <kbd>Ctrl</kbd> <kbd>V</kbd> in <strong>Sign-in code</strong>.
    </li>
    <li>
      Choose <strong>Full access</strong>.
    </li>
    <li>Approve Delulu.</li>
  </ol>
);

function Waiting({ state, session }: Omit<DialogProps, "close">) {
  const { act, pending } = state.dive;
  const { code, approvalSeconds } = session;
  const [again, setAgain] = useState(false);
  useEffect(() => {
    if (!again) return;
    const timer = setTimeout(() => setAgain(false), 2500);
    return () => clearTimeout(timer);
  }, [again]);
  const replaced = code === "replaced";
  return (
    <>
      <div className={replaced ? "dive-code warn" : "dive-code"}>
        <Icon
          name={replaced ? "alert" : code ? "check" : "external"}
          size={20}
        />
        <div role="status">
          <b>
            {replaced
              ? "Something else was copied"
              : code
                ? "Code copied"
                : approvalSeconds == null
                  ? "Getting your code"
                  : "Waiting for your approval"}
          </b>
          <p>
            {replaced
              ? "Copy the code again before you paste it."
              : code
                ? "Press Ctrl+V in Sign-in code."
                : approvalSeconds == null
                  ? "T3 Code opens in your browser."
                  : "Finish these steps in your browser."}
          </p>
        </div>
        {approvalSeconds != null && (
          <span
            className="tabular"
            role="timer"
            aria-label={`${countdown(approvalSeconds)} left`}
          >
            {countdown(approvalSeconds)}
          </span>
        )}
      </div>
      {steps}
      <Problem state={state} />
      <div className="dive-waiting">
        {code && (
          <button
            className="button primary"
            disabled={!!pending}
            onClick={async () => {
              const next = await act({ op: "recopy" });
              if (next && !next.error) setAgain(true);
            }}
          >
            <Icon name={again ? "check" : "copy"} size={16} />
            {again ? "Code copied" : "Copy code again"}
          </button>
        )}
        <button
          className="button"
          disabled={!!pending || approvalSeconds == null}
          onClick={() => void act({ op: "reopen" })}
        >
          <Icon name="external" size={16} />
          Open the page again
        </button>
        <button
          className="button quiet"
          disabled={!!pending}
          onClick={() => void act({ op: "disconnect" })}
        >
          Cancel
        </button>
      </div>
    </>
  );
}

function SignIn({
  state,
  session,
  launch,
  opening,
}: Omit<DialogProps, "close"> & { launch: () => void; opening: boolean }) {
  const { act, pending } = state.dive;
  const [address, setAddress] = useState<string>();
  const [remember, setRemember] = useState(true);
  const url = (address ?? session.endpoint).trim();
  const id = useId();
  const connect = (assisted: boolean) =>
    void act({
      op: "connect",
      url: assisted ? session.endpoint : url,
      assisted,
      remember:
        remember && session.keyring && (assisted || url === session.endpoint),
    });
  return (
    <>
      {!session.running ? (
        <>
          <p>
            {session.saved
              ? "Your sign-in is saved. Dive reconnects when T3 Code is open."
              : "T3 Code is closed. Open it on this computer, then connect here."}
          </p>
          <div className="work-actions">
            <button
              className="button primary"
              disabled={!!pending || opening}
              onClick={launch}
            >
              {opening ? "Opening T3 Code…" : "Open T3 Code"}
            </button>
          </div>
        </>
      ) : session.assisted ? (
        <>
          <p>
            Delulu copies a one-time code and opens T3 Code in your browser.
            There you:
          </p>
          {steps}
          <p>
            Full access lets Dive do what you ask without stopping to check. The
            code replaces what’s on your clipboard.
          </p>
          {session.keyring ? (
            <label className="dive-remember" htmlFor={id}>
              Stay signed in
              <Switch id={id} checked={remember} onChange={setRemember} />
            </label>
          ) : (
            <p>You stay signed in until you quit Delulu.</p>
          )}
          <div className="work-actions">
            {session.saved && (
              <button
                className="button"
                disabled={!!pending}
                onClick={() => void act({ op: "retry" })}
              >
                Try saved sign-in
              </button>
            )}
            <button
              className="button primary"
              disabled={!!pending}
              onClick={() => connect(true)}
            >
              Copy code and open T3
              <Icon name="external" size={16} />
            </button>
          </div>
        </>
      ) : (
        <p>Delulu can’t make a code for this T3 Code. Sign in by hand below.</p>
      )}
      <Problem state={state} />
      <details
        className="dive-manual"
        open={session.running && !session.assisted ? true : undefined}
      >
        <summary>Sign in by hand</summary>
        <p>1. Run this on the computer with T3 Code. Copy the code it shows.</p>
        <div className="dive-command">
          <code>{manualCode}</code>
          <IconButton
            icon="copy"
            label="Copy command"
            size={15}
            onClick={() => void state.copy(manualCode)}
          />
        </div>
        <label>
          2. Check the local address
          <input
            type="url"
            spellCheck={false}
            value={address ?? session.endpoint}
            placeholder="http://127.0.0.1:PORT/mcp"
            onChange={(e) => setAddress(e.target.value)}
          />
        </label>
        <p>
          3. In your browser, paste the code, choose{" "}
          <strong>Full access</strong> and approve Delulu.
        </p>
        <button
          className="button small"
          disabled={!url || !!pending}
          onClick={() => connect(false)}
        >
          Open approval page
          <Icon name="external" size={15} />
        </button>
      </details>
    </>
  );
}

function ModelPicker({
  label,
  hint,
  session,
  value,
  disabled,
  onPick,
  onEffort,
}: {
  label: string;
  hint: string;
  session: DiveSnapshot;
  value: DiveChoice;
  disabled: boolean;
  onPick: (picked: { instance: string; model: string }) => void;
  onEffort: (options: Record<string, string>) => void;
}) {
  const id = useId();
  const key = (instance: string, model: string) =>
    JSON.stringify([instance, model]);
  const model = findModel(session.providers, value);
  const effort = model?.effort;
  const title = (text: string) => text[0].toUpperCase() + text.slice(1);
  return (
    <div className="dive-picker">
      <label htmlFor={id}>{label}</label>
      <p id={`${id}-hint`}>{hint}</p>
      <div>
        <Select
          id={id}
          describedBy={`${id}-hint`}
          disabled={disabled}
          value={model ? key(value.instance, value.model) : ""}
          onChange={(picked) => {
            const [instance, model] = JSON.parse(picked);
            onPick({ instance, model });
          }}
        >
          <option value="" disabled>
            Choose a model
          </option>
          {session.providers.map((p) => (
            <optgroup key={p.id} label={p.name}>
              {p.models.map((m) => (
                <option key={m.id} value={key(p.id, m.id)}>
                  {m.label}
                </option>
              ))}
            </optgroup>
          ))}
        </Select>
        {effort && effort.values.length > 0 && (
          <Select
            id={`${id}-effort`}
            label={`${label} effort`}
            disabled={disabled}
            value={value.options[effort.id] ?? ""}
            onChange={(v) => onEffort(v ? { [effort.id]: v } : {})}
          >
            <option value="">Default effort</option>
            {effort.values.map((v) => (
              <option key={v} value={v}>
                {title(v)} effort
              </option>
            ))}
          </Select>
        )}
      </div>
    </div>
  );
}

function Models({
  state,
  session,
  first,
  done,
}: Omit<DialogProps, "close"> & { first: boolean; done?: () => void }) {
  const { act, pending } = state.dive;
  const saved = session.profile ?? {
    conversation: emptyChoice,
    action: emptyChoice,
    pauseMs: 1200,
  };
  const [edited, setEdited] = useState<DiveProfile>();
  const profile = edited ?? saved;
  const id = useId();
  const locked = session.continuous || isRecording(session);
  const busy = session.busy || session.companionBusy;
  const off = !!pending || state.stopping || locked || busy;
  const dirty = !!edited && JSON.stringify(edited) !== JSON.stringify(saved);
  const complete =
    findModel(session.providers, profile.conversation) &&
    findModel(session.providers, profile.action);
  if (!session.providers.length)
    return (
      <p>T3 Code has no models yet. Turn on a provider there, then return.</p>
    );
  const picker = (role: "conversation" | "action") => ({
    session,
    value: profile[role],
    disabled: off,
    onPick: (picked: { instance: string; model: string }) =>
      setEdited(pickModel(profile, role, picked, session.providers)),
    onEffort: (options: Record<string, string>) =>
      setEdited({ ...profile, [role]: { ...profile[role], options } }),
  });
  return (
    <>
      <ModelPicker
        label="Conversation"
        hint="Follows what you say and writes the replies. Pick something fast."
        {...picker("conversation")}
      />
      <ModelPicker
        label="Actions"
        hint="Does the work on your computer. Pick your most capable model."
        {...picker("action")}
      />
      {!first && (
        <div className="dive-setting">
          <div>
            <label htmlFor={id}>Pause before sending</label>
            <p>How long you’re quiet before Dive sends what it heard.</p>
          </div>
          <Select
            id={id}
            disabled={off}
            value={String(profile.pauseMs)}
            onChange={(v) => setEdited({ ...profile, pauseMs: Number(v) })}
          >
            {[...new Set([800, 1200, 1800, 2500, 3000, saved.pauseMs])]
              .sort((a, b) => a - b)
              .map((t) => (
                <option key={t} value={t}>
                  {t / 1000} s
                </option>
              ))}
          </Select>
        </div>
      )}
      {(first || dirty || locked || busy) && (
        <div className="dive-save">
          <p>
            {locked
              ? "Stop listening to change these."
              : busy
                ? "You can change these when Dive is done."
                : first
                  ? "You can change these later in Dive settings."
                  : "A different model starts a new chat."}
          </p>
          {locked ? (
            <button
              className="button small"
              disabled={!!pending}
              onClick={() => void act({ op: "cancel" })}
            >
              Stop listening
            </button>
          ) : (
            !busy && (
              <button
                className={first ? "button primary" : "button primary small"}
                disabled={off || !complete}
                onClick={async () => {
                  const next = await act({ op: "configure", profile });
                  if (!next || next.error) return;
                  setEdited(undefined);
                  done?.();
                }}
              >
                {first ? "Save and continue" : "Save"}
              </button>
            )
          )}
        </div>
      )}
    </>
  );
}

/** Sign in, wait for approval, then go straight to choosing models. */
export function Connect({
  state,
  session,
  close,
  launch,
  opening,
}: DialogProps & { launch: () => void; opening: boolean }) {
  const done = session.t3 && !!session.profile;
  useEffect(() => {
    if (done) close();
  }, [done]);
  if (session.t3)
    return (
      <Modal title="Choose your models" step="models" close={close}>
        <p>You’re connected. Dive uses two models.</p>
        <Models state={state} session={session} first />
        <Problem state={state} />
      </Modal>
    );
  if (session.connecting && !session.restoring)
    return (
      <Modal title="Finish in your browser" step="waiting" close={close}>
        <Waiting state={state} session={session} />
      </Modal>
    );
  return (
    <Modal
      title="Connect T3 Code"
      step={session.connecting ? "restoring" : String(session.running)}
      close={close}
    >
      {session.connecting ? (
        <p role="status">Using your saved sign-in…</p>
      ) : (
        <SignIn
          state={state}
          session={session}
          launch={launch}
          opening={opening}
        />
      )}
    </Modal>
  );
}

export function DiveSettings({
  state,
  session,
  close,
  connect,
}: DialogProps & { connect: () => void }) {
  const { act, pending } = state.dive;
  const locked = !!pending || state.stopping;
  const busy =
    session.continuous ||
    isRecording(session) ||
    session.busy ||
    session.companionBusy;
  const dictating =
    state.status?.phase === "recording" ||
    state.status?.phase === "transcribing";
  return (
    <Modal title="Dive settings" close={close}>
      {session.t3 && (
        <section>
          <Models state={state} session={session} first={!session.profile} />
        </section>
      )}
      <section>
        <div className="dive-setting">
          <div>
            <label htmlFor="dive-captions">Show replies under the pearl</label>
            <p>Short text on your desktop. Dive never speaks.</p>
          </div>
          <Switch
            id="dive-captions"
            checked={session.captions}
            onChange={(captions) => {
              if (!locked) void act({ op: "options", captions });
            }}
          />
        </div>
        <div className="dive-setting">
          <div>
            <b>Record once</b>
            <p>Say one message and check it before you send it.</p>
          </div>
          <button
            className="button small"
            disabled={locked || busy || dictating}
            onClick={() => {
              close();
              void act({ op: "listen" });
            }}
          >
            <Icon name="mic" size={15} />
            Record
          </button>
        </div>
        {(session.main || session.companion) && !hasChat(session) && (
          <div className="dive-setting">
            <div>
              <b>Last chat</b>
              <p>Dive picks up where you left off.</p>
            </div>
            <button
              className="button small"
              disabled={locked || busy}
              onClick={() => void act({ op: "forget" })}
            >
              Start fresh
            </button>
          </div>
        )}
      </section>
      <section>
        <div className="dive-setting">
          <div>
            <b>T3 Code</b>
            <p>
              {session.t3
                ? session.remembered
                  ? "Connected. Your sign-in is saved."
                  : "Connected until you quit Delulu."
                : session.saved
                  ? "Not connected. Your sign-in is saved."
                  : "Not connected."}
            </p>
          </div>
          {session.t3 || session.saved ? (
            <button
              className="button small"
              disabled={locked || busy}
              onClick={() => void act({ op: "disconnect" })}
            >
              {session.t3 ? "Disconnect" : "Forget sign-in"}
            </button>
          ) : (
            <button className="button small" onClick={connect}>
              Connect
            </button>
          )}
        </div>
      </section>
      <Problem state={state} />
    </Modal>
  );
}
