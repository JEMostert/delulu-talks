import { useCallback, useEffect, useRef, useState } from "react";
import { IconButton, Tag } from "../components/Controls";
import { Icon } from "../components/Icon";
import * as ipc from "../ipc";
import type { AppState } from "../state";
import { useSnapshot } from "../work";

const protocol = {
  wayland: "Wayland",
  xwayland: "XWayland",
  unknown: "Unknown",
};
const name = (win: ipc.DesktopWindow) =>
  win.title || win.app_id || `Window ${win.id}`;

export function WindowSummary({ win }: { win: ipc.DesktopWindow }) {
  return (
    <span>
      <b dir="auto">{name(win)}</b>
      <small>
        {win.app_id ?? "Unknown app"} · {protocol[win.protocol]} · #{win.id}
      </small>
    </span>
  );
}

// This component is keyed by the opaque selection token. On target loss,
// page change or lost permission the preview and pending response are dropped.
function Preview({ win }: { win: ipc.DesktopWindow }) {
  const [frame, setFrame] = useState<ipc.Capture>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function capture() {
    setBusy(true);
    setError("");
    setFrame(undefined);
    try {
      const result = await ipc.captureWindow(win.token);
      if (result.token !== win.token)
        throw new Error("The selected window changed. Select it again.");
      setFrame(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <div className="work-actions">
        <button
          className="button small primary"
          onClick={() => void capture()}
          disabled={busy}
        >
          <Icon name="system" size={16} />{" "}
          {busy ? "Capturing…" : frame ? "Capture again" : "Capture once"}
        </button>
        {frame && (
          <IconButton
            icon="close"
            label="Discard preview"
            onClick={() => setFrame(undefined)}
          />
        )}
      </div>
      {error && (
        <p className="work-error" role="alert">
          {error}
        </p>
      )}
      {frame && (
        <img
          className="work-preview"
          src={`data:image/png;base64,${frame.png}`}
          alt={`Snapshot of ${name(win)}`}
          draggable={false}
        />
      )}
    </>
  );
}

export function Computer({ state }: { state: AppState }) {
  const { stopping, stopVersion } = state;
  const [session, setSession] = useState(stopVersion);
  const [token, setToken] = useState<string>();
  const enabled = session === stopVersion && !stopping;
  const generation = useRef<number | undefined>(undefined);
  const read = useCallback(() => ipc.computer(generation.current), []);
  const { snapshot, error, setSnapshot } = useSnapshot(read, enabled);
  useEffect(() => {
    if (!enabled) {
      generation.current = undefined;
      setSnapshot(undefined);
    } else if (snapshot) {
      if (
        generation.current !== undefined &&
        generation.current !== snapshot.stopGeneration
      )
        setSession(-1);
      generation.current = snapshot.stopGeneration;
    }
  }, [enabled, snapshot, setSnapshot]);
  const desktop = enabled ? snapshot : undefined;
  const selected = desktop?.windows.find((win) => win.token === token);
  useEffect(() => {
    if (!selected) setToken(undefined);
  }, [selected]);
  useEffect(() => {
    const off = ipc.onVoiceHidden(() => setSession(-1)).catch(() => undefined);
    return () => {
      void off.then((fn) => fn?.());
    };
  }, []);

  return (
    <div className="screen work">
      <header className="screen-head">
        <h1>Computer</h1>
        {desktop?.connected && (
          <>
            <span className="muted">Niri {desktop.version}</span>
            <Tag tone="ok">Live · {desktop.windows.length} windows</Tag>
          </>
        )}
      </header>
      {!enabled ? (
        <section className="glass-card work-empty">
          <Icon name="system" size={32} />
          <h2>Observation stopped</h2>
          <button
            className="button"
            disabled={stopping}
            onClick={() => setSession(stopVersion)}
          >
            View windows
          </button>
        </section>
      ) : !desktop?.connected ? (
        <section className="glass-card work-empty" role="status">
          <Icon name="system" size={32} />
          <h2>
            {desktop || error
              ? "Window list unavailable"
              : "Connecting to Niri…"}
          </h2>
          <p className="muted">{error || desktop?.reason}</p>
        </section>
      ) : (
        <div className="work-columns">
          <section className="glass-card work-windows">
            <h2 className="card-label">Open windows</h2>
            {!desktop.windows.length && (
              <p className="work-note">No windows to show.</p>
            )}
            {desktop.windows.map((win) => (
              <button
                key={win.token}
                type="button"
                className="work-option"
                aria-pressed={win.token === token}
                onClick={() => setToken(win.token)}
              >
                <Icon name="system" />
                <WindowSummary win={win} />
                {win.focused && <Tag>Focused</Tag>}
              </button>
            ))}
          </section>
          <div className="work-side">
            <section className="glass-card computer-access">
              <div className="task-heading">
                <h2>Desktop access</h2>
                <Tag tone={desktop.capture ? "ok" : "plain"}>
                  {desktop.capture
                    ? "Capture available"
                    : "Capture unavailable"}
                </Tag>
                {!desktop.input && (
                  <Tag tone="plain">
                    <Icon name="lock" size={13} />
                    Input off
                  </Tag>
                )}
              </div>
              <p className="work-note">{desktop.reason}</p>
            </section>
            <section className="glass-card work-target">
              {selected ? (
                <>
                  <h2 dir="auto">{name(selected)}</h2>
                  <p className="muted">
                    {selected.app_id} · {protocol[selected.protocol]} · Window{" "}
                    {selected.id}
                    {selected.workspace_id &&
                      ` · Workspace ${selected.workspace_id}`}
                    {selected.pid && ` · PID ${selected.pid}`}
                    {selected.width > 0 &&
                      ` · ${selected.width} × ${selected.height}`}
                  </p>
                  {desktop.capture ? (
                    <>
                      <p>
                        Capture this window once for a local preview. Leaving
                        this page discards the image.
                      </p>
                      <Preview key={selected.token} win={selected} />
                    </>
                  ) : (
                    <p>Window capture is unavailable in this session.</p>
                  )}
                </>
              ) : (
                <div className="work-empty" role="status">
                  <Icon name="system" size={32} />
                  <h2>Select a window</h2>
                  <p className="muted">
                    Selecting a window shows its details here. It stays in place
                    and keeps its focus state.
                  </p>
                </div>
              )}
            </section>
          </div>
        </div>
      )}
    </div>
  );
}
