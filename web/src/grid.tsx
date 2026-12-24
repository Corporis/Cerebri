import { Check, File, FileText, Globe, ScanText, Type } from "lucide-react";
import { type MouseEvent, createContext, useContext, useLayoutEffect, useRef, useState } from "react";

import { type Card, thumbnailUrl } from "./api";
import { menuFor } from "./item-menu";
import { clock, cx, origin } from "./parts";

const ICONS = { image: ScanText, link: Globe, text: Type, pdf: FileText, file: File };

/** Items picked to act on together. */
export const Picked = createContext<{
  ids: Set<string>;
  toggle: (id: string, range: boolean) => void;
  clear: () => void;
  register: (order: string[]) => void;
  selectAll: () => void;
} | null>(null);
export const useSelection = () => useContext(Picked)!;

// Use list order, not DOM order: masonry renders one column at a time.
export function useCardList(cards: Card[], open: (id: string) => void) {
  const selection = useSelection();
  useLayoutEffect(() => {
    selection.register(cards.map((card) => card.id));
  }, [selection, cards]);
  return (e: MouseEvent, id: string) => {
    if (selection.ids.size || e.metaKey || e.ctrlKey || e.shiftKey) selection.toggle(id, e.shiftKey);
    else open(id);
  };
}

export function PickCard({ card, overlay }: { card: Card; overlay?: boolean }) {
  const { ids, toggle } = useSelection();
  const picked = ids.has(card.id);
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={picked}
      aria-label={`Select ${card.title}`}
      title="Select · Shift-click for a range"
      onClick={(e) => toggle(card.id, e.shiftKey)}
      className={cx(
        "grid size-5 shrink-0 place-items-center rounded-full border shadow-sm",
        overlay && "absolute top-2 right-2",
        picked ? "border-accent-fill bg-accent-fill text-white" : "border-quiet bg-card text-transparent hover:text-quiet",
      )}
    >
      <Check size={13} />
    </button>
  );
}

export function Tile({ card, open, even }: { card: Card; open: (e: MouseEvent, id: string) => void; even?: boolean }) {
  const Icon = ICONS[card.kind];
  const ratio = card.width && card.height ? card.width / card.height : 1.6;
  const bare = card.kind === "image" && !card.own_title && !even;
  const picked = useSelection().ids.has(card.id);
  return (
    <div {...menuFor(card)} className="relative">
      <button
        type="button"
        onClick={(e) => open(e, card.id)}
        aria-label={card.title}
        className={cx(
          "block w-full overflow-hidden rounded-md border bg-card text-left hover:border-accent-fill",
          picked ? "border-accent-fill outline-1 outline-accent-fill" : "border-line",
        )}
      >
        {(card.has_thumbnail || card.kind === "image") && (
          <div
            className="w-full bg-field"
            // Very tall pages would push everything else away.
            style={{ aspectRatio: even ? 1.6 : Math.max(ratio, 0.5) }}
          >
            {card.has_thumbnail && (
              <img
                src={thumbnailUrl(card.id)}
                alt=""
                loading="lazy"
                className="size-full object-cover object-left-top"
              />
            )}
          </div>
        )}
        <div className={cx("px-2.5", !card.has_thumbnail && card.kind !== "image" && "pr-9", bare ? "py-1.5" : "py-2")}>
          {card.kind === "text" ? (
            <p className="line-clamp-6 whitespace-pre-line break-words text-title">{card.own_title ?? card.excerpt}</p>
          ) : (
            !bare && <p className="line-clamp-2 break-words font-medium">{card.title}</p>
          )}
          {(card.kind === "link" || card.kind === "file") && card.excerpt && (
            <p className="mt-0.5 line-clamp-3 break-words text-note text-quiet">{card.excerpt}</p>
          )}
          <p className={cx("flex items-center gap-1 text-small text-quiet", !bare && "mt-1")}>
            <Icon size={12} className="shrink-0" />
            <span className="truncate">{even ? clock(card.captured_at) : origin(card)}</span>
          </p>
        </div>
      </button>
      <PickCard card={card} overlay />
    </div>
  );
}

/** Columns filled by height, so that reading order stays left to right. */
export function Masonry({ cards, open }: { cards: Card[]; open: (e: MouseEvent, id: string) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    if (!box.current) return;
    const watch = new ResizeObserver(([entry]) => entry && setWidth(entry.contentRect.width));
    watch.observe(box.current);
    return () => watch.disconnect();
  }, []);
  const count = Math.max(1, Math.floor((width + 12) / 222));
  const column = (width - 12 * (count - 1)) / count;
  const columns = Array.from({ length: count }, () => ({ cards: [] as Card[], height: 0 }));
  if (width)
    for (const card of cards) {
      const shortest = columns.reduce((a, b) => (b.height < a.height - 1 ? b : a));
      const ratio = card.width && card.height ? Math.max(card.width / card.height, 0.5) : 1.6;
      const picture = card.kind === "image" || card.has_thumbnail;
      shortest.cards.push(card);
      shortest.height += (picture ? column / ratio : 0) + (card.kind === "image" ? 42 : 110);
    }
  return (
    <div ref={box} className="flex items-start gap-3">
      {columns.map((c, i) => (
        <div key={i} className="flex min-w-0 flex-1 flex-col gap-3">
          {c.cards.map((card) => (
            <Tile key={card.id} card={card} open={open} />
          ))}
        </div>
      ))}
    </div>
  );
}
