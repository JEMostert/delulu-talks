import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as ipc from "../ipc";
import {
  groupByDay,
  RETENTION_DAYS,
  retentionLabel,
  shortensRetention,
  hotkeyKeys,
} from "../helpers";
import { mergeHistory, historySince, type HistoryRange } from "../historyRange";
import { errorText, type AppState } from "../state";
import { IconButton, Keys, Segmented, Select } from "./Controls";
import { Icon } from "./Icon";
import { Transcript } from "./Transcript";

const ranges: { value: HistoryRange; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "week", label: "Week" },
  { value: "all", label: "All" },
];

const startOfDay = (time: number) => new Date(time).setHours(0, 0, 0, 0);

/** The start of today, moving on at midnight and when the window comes back
 * (a timer can sleep through midnight while the computer is suspended). */
function useToday() {
  const [today, setToday] = useState(() => startOfDay(Date.now()));
  useEffect(() => {
    const check = () => setToday(startOfDay(Date.now()));
    const tomorrow = new Date(today);
    tomorrow.setDate(tomorrow.getDate() + 1);
    const timer = setTimeout(check, tomorrow.getTime() - Date.now() + 500);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [today]);
  return today;
}

const PAGE_SIZE = 50;

/** Cancel both pending searches and in-flight appends when filters change,
 * history is cleared, or Dictate unmounts. No transcript cache across visits. */
function useHistory(query: string, since: number | null, version: number) {
  const [page, setPage] = useState<ipc.HistoryPage>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState(false);
  const request = useRef(0);

  const load = useCallback(
    async (previous?: ipc.HistoryPage) => {
      const id = ++request.current;
      setBusy(true);
      setError(false);
      const fetch = (offset: number) =>
        ipc.getHistoryPage(query || null, since, offset, PAGE_SIZE);
      try {
        const next = await fetch(previous?.entries.length ?? 0);
        if (id !== request.current) return;
        const result = mergeHistory(previous, next, since);
        if (!result) {
          // A concurrent edit moved the boundary. Restart at the newest entry.
          const first = await fetch(0);
          if (id === request.current)
            setPage(mergeHistory(undefined, first, since)!);
        } else setPage(result);
      } catch {
        if (id === request.current) setError(true);
      } finally {
        if (id === request.current) setBusy(false);
      }
    },
    [query, since],
  );

  useEffect(() => {
    setPage(undefined);
    setBusy(true);
    setError(false);
    const timer = setTimeout(() => void load(), query ? 200 : 0);
    return () => {
      clearTimeout(timer);
      request.current++;
    };
  }, [load, query, version]);

  // Deleting on a later page should leave the reader in place. If a
  // concurrent request used the old offset, invalidate it and refresh.
  const remove = useCallback(
    async (entryId: string) => {
      const id = request.current;
      await ipc.deleteHistory(entryId);
      if (id !== request.current || busy) return false;
      setPage((current) =>
        current && current.entries.some((entry) => entry.id === entryId)
          ? {
              entries: current.entries.filter((entry) => entry.id !== entryId),
              total: current.total - 1,
            }
          : current,
      );
      return true;
    },
    [busy],
  );
  return { page, busy, error, load, remove };
}

/** Every transcript: search, range, day groups, one line each. */
export function HistoryPanel({ state }: { state: AppState }) {
  const {
    status,
    query,
    setQuery,
    historyVersion,
    models,
    refreshHistory,
    setNotice,
    languages,
    copy,
    insert,
    settings,
    update,
  } = state;
  const [range, setRange] = useState<HistoryRange>("all");
  const [confirmClear, setConfirmClear] = useState(false);
  const retention = settings?.historyRetentionDays ?? 0;
  /** A shorter retention waiting for the user to confirm the deletion. */
  const [pendingRetention, setPendingRetention] = useState<number | null>(null);
  const today = useToday();
  const since = historySince(range, today);
  const { page, busy, error, load, remove } = useHistory(
    query.trim(),
    since,
    historyVersion,
  );
  const deleteEntry = useCallback(
    (id: string) => {
      void remove(id)
        .then((removed) => {
          if (!removed) refreshHistory();
        })
        .catch((e) => setNotice(errorText(e)));
    },
    [remove, refreshHistory, setNotice],
  );
  const groups = useMemo(
    () => groupByDay(page?.entries ?? [], today),
    [page, today],
  );
  const shown = page?.entries.length ?? 0;
  const total = page?.total ?? 0;
  const list = useRef<HTMLDivElement>(null);
  const focusNext = useRef<number | null>(null);
  useEffect(() => {
    if (busy) return;
    if (focusNext.current != null && !error) {
      const next =
        list.current?.querySelectorAll<HTMLButtonElement>(".entry-main")[
          focusNext.current
        ];
      next?.focus();
    }
    focusNext.current = null;
  }, [busy, error]);
  useEffect(() => {
    focusNext.current = null;
    setConfirmClear(false);
    list.current?.scrollTo(0, 0);
  }, [query, since, historyVersion]);
  async function applyRetention(days: number) {
    setPendingRetention(null);
    await update("historyRetentionDays", days);
    refreshHistory();
  }
  const noun = query.trim()
    ? total === 1
      ? "match"
      : "matches"
    : total === 1
      ? "transcript"
      : "transcripts";
  const countTip = page
    ? `Showing ${shown} of ${total} ${noun}`
    : error
      ? "History unavailable"
      : "Loading history";
  return (
    <section className="history glass-card" aria-label="History">
      <div className="history-bar">
        <label className="search">
          <Icon name="search" size={16} />
          <span className="visually-hidden">Search transcripts</span>
          <input
            type="search"
            placeholder="Search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <Segmented
          name="history-range"
          label="Show"
          value={range}
          onChange={setRange}
          options={ranges}
        />
        <span
          className="history-count tabular"
          data-tip={countTip}
          aria-label={countTip}
          role="status"
        >
          {page ? total.toLocaleString() : "…"}
        </span>
        <Select
          id="history-retention"
          label="Keep transcripts for"
          value={String(pendingRetention ?? retention)}
          onChange={(value) => {
            const days = Number(value);
            if (shortensRetention(retention, days)) {
              setConfirmClear(false);
              setPendingRetention(days);
            } else void applyRetention(days);
          }}
        >
          {RETENTION_DAYS.map((days) => (
            <option key={days} value={days}>
              Keep {retentionLabel(days).toLowerCase()}
            </option>
          ))}
        </Select>
        <IconButton
          icon="trash"
          label="Delete all history"
          tone="danger"
          disabled={!total || query !== "" || range !== "all"}
          onClick={() => {
            setPendingRetention(null);
            setConfirmClear(true);
          }}
        />
      </div>
      {pendingRetention !== null && (
        <div className="confirm" role="alert">
          <p>
            Delete transcripts older than {pendingRetention} days? From now on,
            older ones are deleted every day.
          </p>
          <button
            type="button"
            className="button small"
            onClick={() => setPendingRetention(null)}
          >
            Keep them
          </button>
          <button
            type="button"
            className="button small danger"
            onClick={() => void applyRetention(pendingRetention)}
          >
            Delete older
          </button>
        </div>
      )}
      {confirmClear && (
        <div className="confirm" role="alert">
          <p>Delete every transcript? This can’t be undone.</p>
          <button
            type="button"
            className="button small"
            onClick={() => setConfirmClear(false)}
          >
            Keep them
          </button>
          <button
            type="button"
            className="button small danger"
            onClick={() =>
              void ipc
                .clearHistory()
                .then(() => {
                  setConfirmClear(false);
                  return refreshHistory();
                })
                .catch((e) => setNotice(errorText(e)))
            }
          >
            Delete all
          </button>
        </div>
      )}
      <div ref={list} className="history-list" aria-busy={busy}>
        {page && total === 0 ? (
          <div className="empty">
            {query.trim() ? (
              <>
                <p className="empty-title">Nothing matches “{query}”</p>
                <button
                  type="button"
                  className="button small"
                  onClick={() => setQuery("")}
                >
                  Clear search
                </button>
              </>
            ) : range !== "all" ? (
              <>
                <p className="empty-title">
                  Nothing {range === "today" ? "today" : "this week"}
                </p>
                <button
                  type="button"
                  className="button small"
                  onClick={() => setRange("all")}
                >
                  Show all
                </button>
              </>
            ) : (
              <>
                <p className="empty-title">Nothing said yet</p>
                <p>
                  {hotkeyKeys(status?.hotkey.trigger).length ? (
                    <>
                      {status?.hotkey.niri?.hold === false ? "Press" : "Hold"}{" "}
                      <Keys trigger={status?.hotkey.trigger} /> in any app and
                      talk
                    </>
                  ) : (
                    "Set a hotkey to start talking"
                  )}
                </p>
              </>
            )}
          </div>
        ) : (
          groups.map((group) => (
            <section className="day" key={group.label} aria-label={group.label}>
              <h2 className="day-label">{group.label}</h2>
              <ol>
                {group.entries.map((entry) => (
                  <Transcript
                    key={entry.id}
                    entry={entry}
                    languages={languages}
                    model={models.find((m) => m.id === entry.model)}
                    query={query}
                    onCopy={copy}
                    onInsert={insert}
                    onDelete={deleteEntry}
                  />
                ))}
              </ol>
            </section>
          ))
        )}
        {(!page || shown < total) && (
          <div className="history-more">
            {page || error ? (
              <button
                type="button"
                className="button small"
                aria-disabled={busy}
                onClick={(event) => {
                  if (busy) return;
                  if (event.detail === 0) focusNext.current = shown;
                  void load(page);
                }}
              >
                {busy ? "Loading…" : error ? "Try again" : "Load more"}
              </button>
            ) : (
              <span>Loading…</span>
            )}
            {error && <span role="alert">Couldn’t load history.</span>}
            {page && !error && (
              <span className="tabular">
                {shown.toLocaleString()} of {total.toLocaleString()}
              </span>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
