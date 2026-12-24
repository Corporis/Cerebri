import { useQueryClient } from "@tanstack/react-query";
import { ArrowUp, ChevronDown, MessageCircle, Square, SquarePen } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { NAMES, useAgents } from "./agents";
import { call, callLines, localDay, problemOf } from "./api";
import { after, asked, isOpen, type Step, type Turn } from "./chat-steps";
import { TurnView } from "./chat-turn";
import { Button, cx, IconButton } from "./parts";
import type { Related } from "./views";
import { NOTHING_ASKED, recalled, remember } from "./recall";

/** The server takes this many characters, and looks at the last six turns. */
const LONGEST = 4000;
const EARLIER = 6;

const earlier = (turns: Turn[]) =>
  turns
    .flatMap((t) => (t.said ? [{ question: t.question, answer: t.said.answer, items: t.said.items }] : []))
    .slice(-EARLIER);

/** Floats over the bottom of the library. The conversation lasts until the window closes. */
export function ChatBox(props: {
  item?: string;
  /** The items the library is narrowed to, if it is. */
  related?: string;
  relate: (related?: Related) => void;
  settings: () => void;
}) {
  const agents = useAgents();
  const client = useQueryClient();
  const [text, setText] = useState("");
  const [turns, setTurns] = useState<Turn[]>([]);
  const [shown, setShown] = useState(false);
  /** Outlives a cleared conversation, not the window. */
  const recall = useRef(NOTHING_ASKED);
  const next = useRef(0);
  const field = useRef<HTMLTextAreaElement>(null);
  const end = useRef<HTMLDivElement>(null);

  const provider = agents.data?.settings.provider;
  const name = provider ? (NAMES[provider] ?? provider) : null;

  const working = useRef<AbortController | null>(null);
  useEffect(() => () => working.current?.abort(), []);
  const waiting = turns.some(isOpen);

  const send = async (question: string, before: Turn[]) => {
    const id = next.current++;
    const stop = new AbortController();
    working.current?.abort();
    working.current = stop;
    // A turn that was cleared is not found, so what still comes for it is dropped.
    const change = (how: (turn: Turn) => Turn) => setTurns((all) => all.map((t) => (t.id === id ? how(t) : t)));
    const fail = (problem: string) => change((t) => (isOpen(t) ? { ...t, problem } : t));
    setTurns([...before, asked(id, question)]);
    try {
      await callLines<Step>(
        "/chat",
        { text: question, today: localDay(), earlier: earlier(before), open_item: props.item ?? null },
        stop.signal,
        (step) => change((t) => after(t, step, name ?? "The model")),
      );
      fail("Cerebri stopped before the answer was complete. Try again.");
    } catch (e) {
      fail(stop.signal.aborted ? "Stopped." : problemOf(e));
    }
    client.invalidateQueries({ queryKey: ["agents"] });
  };
  const submit = () => {
    const question = text.trim();
    if (!question || waiting || !name) return;
    recall.current = remember(recall.current, question);
    setText("");
    setShown(true);
    void send(question, turns);
  };
  // Codex takes seconds to start and to connect. Nothing of the user's is sent.
  // If it fails, the question itself says why.
  const prepare = useCallback(() => {
    if (provider) void call("POST", "/chat/prepare").catch(() => {});
  }, [provider]);
  const talking = !!turns.length;
  useEffect(() => {
    // Back at a conversation: the next question is likely.
    if (!talking) return;
    window.addEventListener("focus", prepare);
    return () => window.removeEventListener("focus", prepare);
  }, [talking, prepare]);

  useEffect(() => {
    if (shown) end.current?.scrollIntoView({ block: "end" });
  }, [turns, shown]);

  const panel = shown && (talking || (agents.isSuccess && !name));
  return (
    <section
      aria-label="Ask your library"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
        e.stopPropagation();
        setShown(false);
        field.current?.blur();
      }}
      className="pointer-events-auto flex max-h-[min(100%,34rem)] w-140 max-w-full flex-col rounded-lg border border-line bg-card shadow-lg"
    >
      {panel && (
        <>
          <header className="flex shrink-0 items-center gap-1 border-b border-line py-1 pr-1.5 pl-3">
            <h2 className="min-w-0 flex-1 truncate text-note text-quiet">
              {name ? `${name} gets your question and what fits it in your library` : "Ask your library"}
            </h2>
            {talking && (
              <IconButton
                label="New conversation"
                onClick={() => {
                  working.current?.abort();
                  setTurns([]);
                  field.current?.focus();
                }}
              >
                <SquarePen size={14} />
              </IconButton>
            )}
            <IconButton label="Hide the conversation" onClick={() => setShown(false)}>
              <ChevronDown size={15} />
            </IconButton>
          </header>
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-3">
            {!name && (
              <div className="flex items-center gap-3">
                <p className="flex-1 text-quiet">Choose a model to ask about what you saved.</p>
                <Button onClick={props.settings}>Open Settings</Button>
              </div>
            )}
            <ol aria-live="polite" className="space-y-4">
              {turns.map((turn, i) => {
                const ids = turn.said?.items.join(",");
                const showing = !!ids && ids === props.related;
                return (
                  <TurnView
                    key={turn.id}
                    turn={turn}
                    showing={showing}
                    show={() => props.relate(showing || !ids ? undefined : { ids, about: turn.question })}
                    retry={i === turns.length - 1 && name ? () => void send(turn.question, turns.slice(0, -1)) : undefined}
                  />
                );
              })}
            </ol>
            <div ref={end} />
          </div>
        </>
      )}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
        className={cx("flex shrink-0 items-end gap-2 p-2 pl-3", panel && "border-t border-line")}
      >
        <MessageCircle size={15} className="mb-1.5 shrink-0 text-quiet" />
        <textarea
          ref={field}
          rows={1}
          aria-label="Ask your library"
          placeholder={props.item ? "Ask about this item or your library" : "Ask your library"}
          maxLength={LONGEST}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onFocus={() => {
            setShown(true);
            prepare();
          }}
          onKeyDown={(e) => {
            // Return also confirms a Chinese word being typed. WebKit says so
            // only through the old key code.
            if (e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229) return;
            const before = recalled(recall.current, e.key, text, e.currentTarget.selectionEnd);
            if (before) {
              e.preventDefault();
              recall.current = before[0];
              setText(before[1]);
              return;
            }
            if (e.key !== "Enter") return;
            e.preventDefault();
            submit();
          }}
          className="field-sizing-content max-h-32 min-h-7 min-w-0 flex-1 resize-none py-1.25 outline-none placeholder:text-quiet"
        />
        {waiting ? (
          <button
            type="button"
            title="Stop"
            aria-label="Stop"
            onClick={() => working.current?.abort()}
            className="grid size-7 shrink-0 place-items-center rounded-md bg-field hover:brightness-95"
          >
            <Square size={11} fill="currentColor" />
          </button>
        ) : (
          <button
            type="submit"
            title="Ask"
            aria-label="Ask"
            disabled={!text.trim() || !name}
            className="grid size-7 shrink-0 place-items-center rounded-md bg-accent-fill text-white hover:brightness-95 disabled:bg-field disabled:text-quiet"
          >
            <ArrowUp size={15} />
          </button>
        )}
      </form>
    </section>
  );
}
