import { useQuery } from "@tanstack/react-query";
import { Copy } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { get, type Highlight, type Ink, type Item, type Line } from "./api";
import { cx, IconButton, useNotice } from "./parts";

export const INKS: Ink[] = ["yellow", "green", "blue", "pink"];

/** Words someone selected, with what stands around them. */
export interface Chosen {
  quote: string;
  before: string;
  after: string;
  start: number;
  page: number | null;
}

interface Placed {
  from: number;
  to: number;
  mark: Highlight;
}

/** How many characters two texts share, from the end or from the start. */
function shared(a: string, b: string, fromEnd: boolean): number {
  let n = 0;
  while (n < a.length && n < b.length) {
    const [x, y] = fromEnd ? [a[a.length - 1 - n], b[b.length - 1 - n]] : [a[n], b[n]];
    if (x !== y) break;
    n += 1;
  }
  return n;
}

/** Where a highlight is now. The text may have changed since it was made. */
export function place(text: string, mark: Highlight): Placed | null {
  let best: Placed | null = null;
  let score = -1;
  for (let at = text.indexOf(mark.quote); at >= 0; at = text.indexOf(mark.quote, at + 1)) {
    const end = at + mark.quote.length;
    const around =
      shared(text.slice(Math.max(0, at - mark.before.length), at), mark.before, true) +
      shared(text.slice(end, end + mark.after.length), mark.after, false);
    // Between equal places, the one nearest to where it was.
    const value = around + 1 / (1 + Math.abs(at - mark.start));
    if (value > score) {
      score = value;
      best = { from: at, to: end, mark };
    }
  }
  return best;
}

const placeAll = (text: string, marks: Highlight[]) =>
  marks
    .map((m) => place(text, m))
    .filter((p): p is Placed => !!p)
    .sort((a, b) => a.from - b.from);

/** The place in the text that a point of a selection stands for. */
function offsetOf(node: Node, offset: number): number | null {
  const holder = (node instanceof Element ? node : node.parentElement)?.closest("[data-start]");
  if (!holder) return null;
  const range = document.createRange();
  range.setStart(holder, 0);
  range.setEnd(node, offset);
  return Number(holder.getAttribute("data-start")) + range.toString().length;
}

/** Watches the selection inside `children` and offers to highlight it. */
export function Selecting(props: {
  text: string;
  page: number | null;
  save: (chosen: Chosen, color: Ink) => void;
  className?: string;
  children: ReactNode;
}) {
  const { text, page } = props;
  const box = useRef<HTMLDivElement>(null);
  const notice = useNotice();
  const [chosen, setChosen] = useState<(Chosen & { x: number; y: number }) | null>(null);
  useEffect(() => {
    const look = () => {
      const selection = getSelection();
      const area = box.current;
      if (!area || !selection || selection.isCollapsed || !selection.rangeCount) return setChosen(null);
      const range = selection.getRangeAt(0);
      if (!area.contains(range.startContainer)) return setChosen(null);
      const from = offsetOf(range.startContainer, range.startOffset);
      // Past the end of this page or text: up to its end.
      const to = area.contains(range.endContainer)
        ? (offsetOf(range.endContainer, range.endOffset) ?? text.length)
        : text.length;
      if (from === null || to <= from) return setChosen(null);
      const raw = text.slice(from, to);
      const quote = raw.trim();
      if (!quote) return setChosen(null);
      const start = from + raw.indexOf(quote);
      const end = start + quote.length;
      const at = range.getBoundingClientRect();
      const home = area.getBoundingClientRect();
      setChosen({
        quote,
        start,
        page,
        before: text.slice(Math.max(0, start - 60), start),
        after: text.slice(end, end + 60),
        x: Math.min(Math.max(at.left + at.width / 2 - home.left, 80), home.width - 80),
        y: at.top - home.top,
      });
    };
    document.addEventListener("selectionchange", look);
    return () => document.removeEventListener("selectionchange", look);
  }, [text, page]);
  return (
    <div ref={box} className={cx("relative", props.className)}>
      {props.children}
      {chosen && (
        <div
          role="toolbar"
          aria-label="Highlight"
          // A press would otherwise clear the selection first.
          onMouseDown={(e) => e.preventDefault()}
          style={{ left: chosen.x, top: chosen.y }}
          className="absolute z-20 flex -translate-x-1/2 -translate-y-[calc(100%+6px)] items-center gap-1 rounded-lg border border-line bg-card p-1 shadow-lg"
        >
          {INKS.map((color) => (
            <button
              key={color}
              type="button"
              title={`Highlight in ${color}`}
              aria-label={`Highlight in ${color}`}
              onClick={() => {
                const { x: _x, y: _y, ...what } = chosen;
                props.save(what, color);
                getSelection()?.removeAllRanges();
              }}
              className="grid size-6 place-items-center rounded-sm hover:bg-hover"
            >
              <span className="size-3.5 rounded-full" style={{ background: `var(--ink-${color})` }} />
            </button>
          ))}
          <IconButton
            label="Copy"
            onClick={() => navigator.clipboard.writeText(chosen.quote).then(() => notice({ text: "Text copied" }))}
          >
            <Copy size={13} />
          </IconButton>
        </div>
      )}
    </div>
  );
}

interface Marking {
  marks: Highlight[];
  active: string | null;
  choose: (id: string) => void;
  save: (chosen: Chosen, color: Ink) => void;
}

/** Brings the chosen highlight into view. */
function useActive(active: string | null, ready: unknown) {
  useEffect(() => {
    if (active) document.querySelector(`[data-mark="${active}"]`)?.scrollIntoView({ block: "center", behavior: "smooth" });
  }, [active, ready]);
}

export function TextReader({ text, marks, active, choose, save }: Marking & { text: string }) {
  useActive(active, null);
  const placed = placeAll(text, marks);
  const paragraphs: { start: number; text: string }[] = [];
  for (const found of text.matchAll(/[^\n]+/g)) paragraphs.push({ start: found.index, text: found[0] });
  return (
    <Selecting text={text} page={null} save={save} className="space-y-4 break-words text-read select-text">
      {paragraphs.map((p) => {
        const pieces: ReactNode[] = [];
        let at = 0;
        for (const { from, to, mark } of placed) {
          const a = Math.max(from - p.start, at);
          const b = Math.min(to - p.start, p.text.length);
          if (b <= a) continue;
          if (a > at) pieces.push(p.text.slice(at, a));
          pieces.push(
            <mark
              key={mark.id}
              data-mark={mark.id}
              title={mark.note ?? undefined}
              onClick={() => choose(mark.id)}
              className={cx("cursor-pointer rounded-xs text-inherit", active === mark.id && "outline-2 outline-accent-fill")}
              style={{ background: `var(--ink-${mark.color}-soft)` }}
            >
              {p.text.slice(a, b)}
            </mark>,
          );
          at = b;
        }
        pieces.push(p.text.slice(at));
        return (
          <p key={p.start} data-start={p.start}>
            {pieces}
          </p>
        );
      })}
    </Selecting>
  );
}

/** An image with its text over it as real text, to be selected, copied and marked. */
export function Sheet(props: {
  href: string;
  label: string;
  width: number;
  height: number;
  lines: Line[];
  boxes?: boolean;
  className?: string;
  placed?: Placed[];
  active?: string | null;
  choose?: (id: string) => void;
}) {
  const { width: w, height: h, lines } = props;
  let start = 0;
  return (
    <svg
      viewBox={`0 0 ${w} ${h}`}
      role="img"
      aria-label={props.label}
      className={props.className}
      style={{ width: w, height: "auto", aspectRatio: `${w} / ${h}` }}
    >
      <image href={props.href} width={w} height={h} />
      {lines.map((line, i) => {
        const from = start;
        start += line.text.length + 1;
        const height = line.height * h;
        return (
          <g key={i}>
            {props.placed?.map(({ from: a, to: b, mark }) => {
              const x0 = Math.max(a - from, 0) / line.text.length;
              const x1 = Math.min(b - from, line.text.length) / line.text.length;
              return x1 > x0 ? (
                <rect
                  key={mark.id}
                  data-mark={mark.id}
                  x={(line.x + line.width * x0) * w}
                  y={line.y * h}
                  width={line.width * (x1 - x0) * w}
                  height={height}
                  fill={`var(--ink-${mark.color})`}
                  stroke={props.active === mark.id ? "#007aff" : "none"}
                  style={{ mixBlendMode: "multiply", opacity: 0.55 }}
                />
              ) : null;
            })}
            {props.boxes && (
              <rect
                x={line.x * w}
                y={line.y * h}
                width={line.width * w}
                height={height}
                fill="#007aff22"
                stroke="#007aff"
                strokeWidth={1}
                vectorEffect="non-scaling-stroke"
              />
            )}
            <text
              data-start={from}
              x={line.x * w}
              y={line.y * h + height * 0.8}
              fontSize={height * 0.85}
              textLength={line.width * w}
              lengthAdjust="spacingAndGlyphs"
              fill="transparent"
              className="cursor-text select-text"
              onClick={() => {
                const hit = props.placed?.find((p) => p.from < from + line.text.length && p.to > from);
                if (hit && getSelection()?.isCollapsed) props.choose?.(hit.mark.id);
              }}
            >
              {line.text}
            </text>
          </g>
        );
      })}
    </svg>
  );
}

function PdfPage({ item, number, marks, active, choose, save }: Marking & { item: Item; number: number }) {
  const box = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  useEffect(() => {
    if (!box.current) return;
    const watch = new IntersectionObserver(([e]) => e?.isIntersecting && setNear(true), { rootMargin: "1200px" });
    watch.observe(box.current);
    return () => watch.disconnect();
  }, []);
  const [w, h] = item.sheets[number]!;
  const lines = useQuery({
    queryKey: ["page", item.id, number],
    queryFn: () => get<Line[]>(`/items/${item.id}/pages/${number}`),
    enabled: near,
    staleTime: Number.POSITIVE_INFINITY,
  });
  const text = (lines.data ?? []).map((l) => l.text).join("\n");
  const own = marks.filter((m) => m.page === number);
  useActive(own.some((m) => m.id === active) ? active : null, lines.data);
  return (
    <div
      ref={box}
      data-page={number}
      className="mx-auto mb-4 w-full max-w-200 overflow-visible rounded-sm border border-line bg-white"
      style={{ aspectRatio: `${w} / ${h}` }}
    >
      {near && (
        <Selecting text={text} page={number} save={save}>
          <Sheet
            href={`/app/items/${item.id}/pages/${number}/image?width=1600`}
            label={`Page ${number + 1}`}
            width={w}
            height={h}
            lines={lines.data ?? []}
            placed={placeAll(text, own)}
            active={active}
            choose={choose}
            className="!w-full"
          />
        </Selecting>
      )}
    </div>
  );
}

export function PdfReader(props: Marking & { item: Item }) {
  const { item, active, marks } = props;
  // A page far away has not drawn its highlights yet.
  useEffect(() => {
    const page = marks.find((m) => m.id === active)?.page;
    if (page != null) document.querySelector(`[data-page="${page}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active, marks]);
  return (
    <div className="min-w-0 flex-1 overflow-y-auto bg-field p-6 pb-24">
      {item.sheets.map((_, i) => (
        <PdfPage key={i} {...props} number={i} />
      ))}
    </div>
  );
}
