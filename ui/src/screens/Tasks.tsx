import { memo, useEffect, useState } from "react";
import { IconButton, Select, Tag } from "../components/Controls";
import { Icon } from "../components/Icon";
import * as ipc from "../ipc";
import type { AppState } from "../state";
import { finished, spokenUpdate, useQueue } from "../work";
import { VoicePlayer } from "./Voice";

const statusNames: Record<ipc.Task["status"], string> = {
  queued: "Queued",
  running: "Running",
  blocked: "Blocked",
  paused: "Paused",
  done: "Done",
  failed: "Failed",
  cancelled: "Cancelled",
  interrupted: "Interrupted",
};

function tone(status: ipc.Task["status"]) {
  switch (status) {
    case "done":
      return "ok";
    case "blocked":
    case "failed":
    case "interrupted":
      return "warn";
    case "running":
      return;
    default:
      return "plain";
  }
}

function Replies({ state, queue }: { state: AppState; queue?: ipc.Queue }) {
  const { status, reply, setReply, setNotice, stopVersion } = state;
  const [playing, setPlaying] = useState(false);
  const [player] = useState(
    () =>
      new VoicePlayer((phase, error) => {
        setPlaying(phase !== "idle");
        if (error) setNotice(error);
      }),
  );

  useEffect(() => {
    function stop() {
      player.stop();
      setReply(undefined);
    }
    const hidden = () => {
      if (document.hidden) stop();
    };
    const off = ipc.onVoiceHidden(stop).catch(() => undefined);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      player.stop();
      document.removeEventListener("visibilitychange", hidden);
      void off.then((fn) => fn?.());
    };
  }, [player, setReply, stopVersion, queue?.stopGeneration]);

  useEffect(() => {
    if (status?.phase !== "idle") {
      player.stop();
      return;
    }
    if (!queue || !reply?.ids.length || document.hidden) return;
    if (reply.stopGeneration !== queue.stopGeneration) {
      setReply(undefined);
      return;
    }
    const text = spokenUpdate(queue, reply.ids);
    if (!text) return;
    setReply(undefined);
    void player.play({ text, lang: "en", voice: reply.voice });
  }, [queue, reply, setReply, player, status?.phase]);

  if (!playing && !reply?.ids.length) return null;
  return (
    <button
      className="button small"
      onClick={() => {
        player.stop();
        setReply(undefined);
      }}
    >
      <Icon name="volume" size={16} /> {playing ? "Stop reply" : "Mute reply"}
    </button>
  );
}

type Act = ReturnType<typeof useQueue>["act"];

const taskDate = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});

// Mic levels update the app many times per second while dictating.
// Avoid re-rendering every history entry on each audio sample.
export const TaskRow = memo(function TaskRow({
  task: t,
  busy,
  act,
  copy,
}: {
  task: ipc.Task;
  busy: boolean;
  act: Act;
  copy: (text: string) => void;
}) {
  const running = t.status === "running";
  const paused = t.status === "paused";
  const [full, setFull] = useState<Pick<ipc.Task, "detail" | "result">>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const { detail, result } = full ?? t;
  async function expand() {
    setError("");
    setLoading(true);
    try {
      setFull(await ipc.taskResult(t.id));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  return (
    <li className="task-row">
      <div className="task-line">
        <Tag tone={tone(t.status)}>{statusNames[t.status]}</Tag>
        <b>{t.title}</b>
        <time dateTime={new Date(t.created).toISOString()}>
          {taskDate.format(t.created)}
        </time>
        {!finished(t) && (
          <div className="work-actions">
            {t.canSave && (
              <button
                className="button primary small"
                disabled={busy}
                onClick={() => void act({ op: "save", id: t.id })}
              >
                Save as file
              </button>
            )}
            {(paused || t.canPause) && (
              <button
                className="button small"
                disabled={busy || t.stopping}
                onClick={() =>
                  void act({ op: paused ? "resume" : "pause", id: t.id })
                }
              >
                {paused ? "Resume" : "Pause"}
              </button>
            )}
            <button
              className="button small quiet"
              disabled={busy || t.stopping}
              onClick={() => void act({ op: "cancel", id: t.id })}
            >
              Cancel
            </button>
          </div>
        )}
      </div>
      <p className="task-detail">{detail}</p>
      {running && (
        <>
          <div
            className="bar"
            role="progressbar"
            aria-label={t.title}
            aria-valuenow={t.progress}
          >
            <span style={{ transform: `scaleX(${t.progress / 100})` }} />
          </div>
          <p className="task-resource">
            <Icon name="lock" size={14} /> {t.id.slice(0, 8)} owns {t.resource}{" "}
            · {t.progress}%
          </p>
        </>
      )}
      {result && (
        <div className="task-result">
          <pre>{result}</pre>
          <IconButton
            icon="copy"
            label={
              t.truncated && !full ? "Copy visible excerpt" : "Copy result"
            }
            onClick={() => copy(result)}
          />
        </div>
      )}
      {t.truncated && (
        <div className="work-actions">
          <button
            type="button"
            className="button small"
            disabled={loading}
            onClick={() => (full ? setFull(undefined) : void expand())}
          >
            {full ? "Show excerpt" : loading ? "Loading…" : "Show full result"}
          </button>
          {error && (
            <span className="work-error" role="alert">
              {error}
            </span>
          )}
        </div>
      )}
      <details>
        <summary>
          Task {t.id.slice(0, 8)}
          {t.depends.length > 0 &&
            ` · ${t.depends.length} prerequisite${t.depends.length === 1 ? "" : "s"}`}
        </summary>
        <div className="task-ids">
          <span>ID</span>
          <code>{t.id}</code>
          <span>Resource</span>
          <code>{t.resource}</code>
          {!!t.depends.length && (
            <>
              <span>Depends on</span>
              <code>{t.depends.join("\n")}</code>
            </>
          )}
        </div>
      </details>
    </li>
  );
});

export function Tasks({ state }: { state: AppState }) {
  const { navigate, copy, stopping } = state;
  const { queue, act, error, busy } = useQueue(stopping);
  const [confirm, setConfirm] = useState(false);
  const active = queue?.tasks.filter((t) => !finished(t)) ?? [];
  const history = queue?.tasks.filter(finished) ?? [];
  const running = active.filter((t) => t.status === "running").length;
  function rows(list: ipc.Task[]) {
    return (
      <ul>
        {list.map((t) => (
          <TaskRow key={t.id} task={t} busy={busy} act={act} copy={copy} />
        ))}
      </ul>
    );
  }
  return (
    <div className="screen work">
      <header className="screen-head">
        <h1>Tasks</h1>
        <Replies state={state} queue={queue} />
        <button
          className="button primary small"
          onClick={() => navigate("Assistant")}
        >
          <Icon name="plus" size={15} />
          New task
        </button>
      </header>
      <div className="work-stack">
        {error && (
          <p className="work-error" role="alert">
            {error}
          </p>
        )}
        {!queue ? (
          !error && (
            <p role="status">
              {stopping ? "Stopping tasks…" : "Loading tasks…"}
            </p>
          )
        ) : (
          <>
            <section className="glass-card">
              <div className="task-heading">
                <h2>Queue</h2>
                <Tag>{running} running</Tag>
                <Tag tone={queue.waiting >= queue.capacity ? "warn" : "plain"}>
                  {queue.waiting} / {queue.capacity} waiting
                </Tag>
                <label
                  htmlFor="task-workers"
                  data-tip="Maximum number of independent tasks running together"
                >
                  Workers
                </label>
                <Select
                  id="task-workers"
                  value={String(queue.workers)}
                  disabled={busy}
                  onChange={(count) =>
                    void act({ op: "workers", count: Number(count) })
                  }
                >
                  {Array.from({ length: 8 }, (_, i) => (
                    <option key={i} value={i + 1}>
                      {i + 1}
                    </option>
                  ))}
                </Select>
              </div>
              {active.length ? (
                rows(active)
              ) : (
                <p className="work-note">
                  The queue is empty. Add a task in Assistant or send one from
                  the local CLI.
                </p>
              )}
            </section>
            <section className="glass-card">
              <div className="task-heading">
                <h2>History</h2>
                {history.length > 0 &&
                  (confirm ? (
                    <>
                      <span>
                        Clear finished tasks? Files will stay on disk.
                      </span>
                      <button
                        className="button small"
                        onClick={() => setConfirm(false)}
                      >
                        Keep
                      </button>
                      <button
                        className="button small danger"
                        disabled={busy}
                        onClick={() => {
                          setConfirm(false);
                          void act({ op: "clear" });
                        }}
                      >
                        Clear
                      </button>
                    </>
                  ) : (
                    <button
                      className="button small quiet"
                      onClick={() => setConfirm(true)}
                    >
                      Clear finished
                    </button>
                  ))}
              </div>
              {history.length ? (
                rows(history)
              ) : (
                <p className="work-note">
                  Completed, failed and interrupted tasks appear here with their
                  results.
                </p>
              )}
            </section>
          </>
        )}
      </div>
    </div>
  );
}
