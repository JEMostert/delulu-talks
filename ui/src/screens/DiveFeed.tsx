import { useLayoutEffect, useRef } from "react";
import { IconButton } from "../components/Controls";
import { checklist } from "../dive";
import type { DiveCard, DiveSnapshot } from "../ipc";

function Reply({
  user,
  text,
  copy,
}: {
  user?: boolean;
  text: string;
  copy: (text: string) => void;
}) {
  const items = !user && checklist(text);
  return (
    <div className={user ? "dive-entry user" : "dive-entry"}>
      <b className={user ? "visually-hidden" : undefined}>
        {user ? "You" : "Delulu"}
      </b>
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
      <IconButton
        icon="copy"
        label={user ? "Copy your message" : "Copy reply"}
        size={15}
        onClick={() => copy(text)}
      />
    </div>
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
      {card.rows.length > 0 && (
        <dl>
          {card.rows.map(([label, value], i) => (
            <div key={i}>
              <dt>{label}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      )}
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

export function Feed({
  session,
  copy,
}: {
  session: DiveSnapshot;
  copy: (text: string) => void;
}) {
  const { messages, asked, reply, card } = session;
  const drawing = Boolean(session.drawing);
  const feed = useRef<HTMLDivElement>(null);
  const top = useRef(0);
  const follow = useRef(true);
  // Show each new message from its first line. Scrolling up to read stops
  // that until you return to the end.
  useLayoutEffect(() => {
    const el = feed.current!;
    const last = el.firstElementChild?.lastElementChild as HTMLElement | null;
    if (follow.current && last) el.scrollTop = last.offsetTop - 12;
  }, [
    messages.length,
    messages.at(-1)?.text,
    asked,
    reply,
    card?.title,
    drawing,
  ]);
  return (
    <div
      className="dive-feed"
      role="log"
      aria-label="Conversation"
      tabIndex={0}
      ref={feed}
      onScroll={(e) => {
        const el = e.currentTarget;
        const end = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        if (end) follow.current = true;
        else if (el.scrollTop < top.current - 4) follow.current = false;
        top.current = el.scrollTop;
      }}
    >
      <div className="dive-thread-list">
        {messages.map((m, i) => (
          <div className="dive-turn" key={i}>
            {(m.text || !m.card) && (
              <Reply copy={copy} user={m.user} text={m.text} />
            )}
            {m.card && <Artifact card={m.card} />}
          </div>
        ))}
        {session.drawing && (
          <figure className="dive-drawing">
            <figcaption>Kleki · Separate canvas</figcaption>
            <img
              src={`data:image/png;base64,${session.drawing}`}
              alt="Live Kleki canvas with Dive’s oyster pointer"
            />
          </figure>
        )}
        {asked && (
          <div className="dive-turn">
            <Reply copy={copy} user text={asked} />
          </div>
        )}
        {(reply || card) && (
          <div className="dive-turn">
            {reply && <Reply copy={copy} text={reply} />}
            {card && (
              <Artifact
                card={{
                  title: card.title,
                  text: "",
                  items: [],
                  bars: [],
                  rows: card.rows.map((r) => [r.label, r.value]),
                }}
              />
            )}
          </div>
        )}
      </div>
    </div>
  );
}
