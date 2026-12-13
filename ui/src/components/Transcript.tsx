import { memo, useMemo, useState } from "react";
import type * as ipc from "../ipc";
import {
  formatDate,
  formatMs,
  formatTime,
  highlight,
  languageName,
} from "../helpers";
import { historyDiff } from "../historyDiff";
import { IconButton } from "./Controls";
import { Icon } from "./Icon";

type Props = {
  entry: ipc.HistoryEntry;
  languages: ipc.Language[];
  model?: ipc.ModelStatus;
  onCopy: (text: string) => void;
  /** `raw`: insert what was said, as shown when Cleaned up is off. */
  onInsert: (entry: ipc.HistoryEntry, raw: boolean) => void;
  onDelete: (id: string) => void;
  /** Highlighted in the text. */
  query?: string;
};

/**
 * One dictation on one line. Click or Enter opens the full text and the
 * cleaned-up/raw toggle; copy, insert again and delete show on hover or focus.
 */
export const Transcript = memo(function Transcript({
  entry,
  languages,
  model,
  onCopy,
  onInsert,
  onDelete,
  query = "",
}: Props) {
  const [open, setOpen] = useState(false);
  const [cleaned, setCleaned] = useState(true);
  const raw = entry.raw !== entry.text ? entry.raw : undefined;
  const shown = cleaned ? entry.text : (entry.raw ?? entry.text);
  const actions = (
    <div className="entry-actions">
      <IconButton icon="copy" label="Copy" onClick={() => onCopy(shown)} />
      <IconButton
        icon="insert"
        label="Insert again"
        onClick={() => onInsert(entry, !cleaned && entry.raw != null)}
      />
      <IconButton
        icon="trash"
        label="Delete"
        tone="danger"
        onClick={() => onDelete(entry.id)}
      />
    </div>
  );
  return (
    <li className={`entry ${open ? "open" : ""}`}>
      <button
        type="button"
        className="entry-main"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <time
          className="entry-time tabular"
          dateTime={new Date(entry.createdAt).toISOString()}
          data-tip={formatDate(entry.createdAt)}
        >
          {formatTime(entry.createdAt)}
        </time>
        <span className="entry-text">
          {highlight(shown, query).map((part, i) =>
            part.match ? <mark key={i}>{part.text}</mark> : part.text,
          )}
        </span>
        <span className="entry-meta">
          <span
            className="tag plain entry-lang"
            data-tip={languageName(entry.language, languages)}
          >
            <span aria-hidden="true">{entry.language.toUpperCase()}</span>
            <span className="visually-hidden">
              {languageName(entry.language, languages)}
            </span>
          </span>
          {entry.topic && (
            <span className="entry-topic" data-tip="Topic cleanup heard">
              {entry.topic}
            </span>
          )}
          {!open && (
            <span
              className="tabular"
              data-tip="From letting go of the hotkey to text inserted"
            >
              {formatMs(entry.totalMs)}
            </span>
          )}
        </span>
      </button>
      {open ? (
        <div className="entry-details">
          <div className="entry-more">
            {raw != null && (
              <button
                type="button"
                className="entry-toggle"
                aria-label="Cleaned up"
                aria-pressed={cleaned}
                data-tip={
                  cleaned
                    ? "Showing the cleaned-up text. Click for what you said."
                    : "Showing what you said. Click for the cleaned-up text."
                }
                onClick={() => setCleaned(!cleaned)}
              >
                <Icon name="cleanup" size={14} />
                {cleaned ? "Cleaned up" : "Original"}
              </button>
            )}
            {actions}
          </div>
          {raw != null && <Changes raw={raw} cleaned={entry.text} />}
          <div className="entry-stats">
            <span className="entry-model" data-tip={entry.model}>
              <Icon name="chip" size={15} />
              <span className="visually-hidden">Speech model </span>
              {model
                ? `${model.engine === "whisper" ? "Whisper " : ""}${model.label.replace(/ \(.*\)$/, "")}`
                : entry.model}
            </span>
            <dl className="entry-timings tabular">
              <div>
                <dt>Audio</dt>
                <dd>{formatMs(entry.audioMs)}</dd>
              </div>
              <div>
                <dt>Transcription</dt>
                <dd>{formatMs(entry.sttMs)}</dd>
              </div>
              {entry.cleanupMs != null && (
                <div>
                  <dt>Cleanup</dt>
                  <dd>{formatMs(entry.cleanupMs)}</dd>
                </div>
              )}
              <div data-tip="From releasing the hotkey to delivering the text">
                <dt>Total</dt>
                <dd>{formatMs(entry.totalMs)}</dd>
              </div>
            </dl>
          </div>
        </div>
      ) : (
        actions
      )}
    </li>
  );
});

/** Only mounted for expanded rows. Keep the comparison separate from the
 * selected text so copying and reinserting always use a complete transcript. */
function Changes({ raw, cleaned }: { raw: string; cleaned: string }) {
  const parts = useMemo(() => historyDiff(raw, cleaned), [raw, cleaned]);
  return (
    <details
      className="entry-changes"
      open={Math.max(raw.length, cleaned.length) <= 320}
    >
      <summary>
        <Icon name="chevron" size={13} />
        Changes
      </summary>
      <p dir="auto">
        {parts.map(({ kind, text }, i) => {
          if (kind === "same") return text;
          const Tag = kind === "removed" ? "del" : "ins";
          return (
            <Tag key={i}>
              <span className="visually-hidden">{kind} </span>
              {text}
            </Tag>
          );
        })}
      </p>
    </details>
  );
}
