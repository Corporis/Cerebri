import { Check, ChevronRight, ListFilter, LoaderCircle } from "lucide-react";
import { useEffect, useState } from "react";

import type { Turn } from "./chat-steps";
import { cx } from "./parts";

/** Seconds since then, once it takes long enough to wonder. */
function Seconds({ since }: { since: number }) {
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  }, []);
  const seconds = Math.floor((now - since) / 1000);
  return seconds < 2 ? null : (
    <span aria-hidden className="shrink-0 tabular-nums">
      {seconds} s
    </span>
  );
}

/** What was done and what is being done; one line once the answer is there. */
function Steps({ turn }: { turn: Turn }) {
  const past = turn.past.map((text, i) => (
    <li key={i} className="flex items-start gap-1.5">
      <Check size={13} className="mt-0.5 shrink-0" />
      <span className="min-w-0 break-words">{text}</span>
    </li>
  ));
  if (turn.said) {
    return (
      <details className="group text-note text-quiet">
        <summary className="flex w-fit cursor-default list-none items-center gap-1 [&::-webkit-details-marker]:hidden">
          <ChevronRight size={13} className="shrink-0 group-open:rotate-90" />
          {`${past.length} steps, ${((turn.took ?? 0) / 1000).toFixed(1)} s`}
        </summary>
        <ol className="mt-1 space-y-0.5">{past}</ol>
      </details>
    );
  }
  return (
    <ol role="status" className="space-y-0.5 text-note text-quiet">
      {past}
      {!turn.problem && (
        <li className="flex items-start gap-1.5">
          <LoaderCircle size={13} className="mt-0.5 shrink-0 animate-spin" />
          <span className="min-w-0 break-words">{turn.doing}</span>
          <Seconds key={turn.since} since={turn.since} />
        </li>
      )}
    </ol>
  );
}

/** A question, the steps to its answer, and the answer. */
export function TurnView(props: {
  turn: Turn;
  /** The library shows just the items of this answer. */
  showing: boolean;
  show: () => void;
  retry?: () => void;
}) {
  const { turn, showing, show, retry } = props;
  const { said, problem } = turn;
  return (
    <li className="space-y-2">
      <p className="ml-auto w-fit max-w-[85%] rounded-lg bg-accent-soft px-3 py-1.5 break-words whitespace-pre-wrap select-text">
        {turn.question}
      </p>
      <Steps turn={turn} />
      {!said && turn.words && (
        <p className="break-words whitespace-pre-wrap select-text">
          {turn.words.trimStart()}
          {!problem && (
            <span aria-hidden className="ml-0.5 inline-block h-3.5 w-0.5 animate-pulse bg-accent-fill align-text-bottom" />
          )}
        </p>
      )}
      {said && (
        <div>
          <p className="break-words whitespace-pre-wrap select-text">{said.answer}</p>
          {said.open_item_kept_out && (
            <p className="mt-1.5 text-note text-quiet">The open item is kept from agents, so it was not used.</p>
          )}
          {!!said.items.length && (
            <button
              type="button"
              aria-pressed={showing}
              onClick={show}
              className={cx(
                "mt-2 flex h-6 items-center gap-1.5 rounded-md px-2 text-note",
                showing ? "bg-accent-soft text-accent" : "bg-field hover:brightness-95",
              )}
            >
              <ListFilter size={13} />
              {`Show ${said.items.length === 1 ? "the related item" : `${said.items.length} related items`}`}
            </button>
          )}
        </div>
      )}
      {problem && (
        <p className="text-bad">
          {problem}{" "}
          {retry && (
            <button type="button" className="font-medium text-accent" onClick={retry}>
              Try again
            </button>
          )}
        </p>
      )}
    </li>
  );
}
