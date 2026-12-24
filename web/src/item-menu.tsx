import { useQueryClient } from "@tanstack/react-query";
import { type KeyboardEvent, type MouseEvent, useEffect, useLayoutEffect, useRef, useState } from "react";

import { type Card, call } from "./api";
import { useSelection } from "./grid";
import { useBulk } from "./organize";
import { useNotice } from "./parts";

const EDGE = 8;

/** Marks the element of a card, for a right click on it to find. */
export const menuFor = (card: Card) => ({
  "data-item": card.id,
  "data-archived": card.archived || undefined,
  "data-trashed": card.trashed || undefined,
});

interface Target {
  id: string;
  archived: boolean;
  trashed: boolean;
  x: number;
  y: number;
}

/** The menu of the card that was right-clicked, and the handler that opens it. */
export function useItemMenu(open: (id: string) => void) {
  const [target, setTarget] = useState<Target | null>(null);
  const onContextMenu = (e: MouseEvent) => {
    const card = e.target instanceof Element ? e.target.closest<HTMLElement>("[data-item]") : null;
    if (!card) return;
    e.preventDefault();
    const { item, archived, trashed } = card.dataset;
    setTarget({ id: item!, archived: !!archived, trashed: !!trashed, x: e.clientX, y: e.clientY });
  };
  const menu = target && (
    <ItemMenu key={`${target.id} ${target.x} ${target.y}`} target={target} open={open} close={() => setTarget(null)} />
  );
  return { menu, onContextMenu };
}

function ItemMenu({ target, open, close }: { target: Target; open: (id: string) => void; close: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const client = useQueryClient();
  const notice = useNotice();
  const { ids, clear } = useSelection();
  // Like the Finder: a card of the selection stands for all of it.
  const all = ids.has(target.id);
  const { act, trash, n } = useBulk(all ? [...ids] : [target.id], all ? clear : undefined);
  const many = all && ids.size > 1;

  useLayoutEffect(() => {
    const menu = box.current!;
    const before = document.activeElement;
    menu.showPopover();
    menu.style.left = `${Math.max(EDGE, Math.min(target.x, innerWidth - menu.offsetWidth - EDGE))}px`;
    menu.style.top = `${Math.max(EDGE, Math.min(target.y, innerHeight - menu.offsetHeight - EDGE))}px`;
    menu.focus();
    return () => {
      if (before instanceof HTMLElement) before.focus({ preventScroll: true });
    };
  }, [target]);
  // Not an "auto" popover: letting go of the right button would close that.
  useEffect(() => {
    const away = (e: Event) => {
      if (!(e.target instanceof Node && box.current?.contains(e.target))) close();
    };
    const names = ["pointerdown", "scroll", "resize", "blur"];
    for (const name of names) window.addEventListener(name, away, true);
    return () => {
      for (const name of names) window.removeEventListener(name, away, true);
    };
  }, [close]);

  const onKeyDown = (e: KeyboardEvent) => {
    // The page has its own Escape and Delete.
    e.stopPropagation();
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      close();
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const items = [...box.current!.querySelectorAll("button")];
    const at = items.findIndex((b) => b === document.activeElement);
    const next = e.key === "ArrowDown" ? at + 1 : at < 0 ? items.length - 1 : at - 1;
    items[(next + items.length) % items.length]?.focus();
  };
  const putBack = () =>
    call("POST", `/items/${target.id}/restore`).then(
      () => client.invalidateQueries(),
      (e: Error) => notice({ text: e.message, bad: true }),
    );
  const entry = (label: string, run: () => unknown) => (
    <button
      type="button"
      role="menuitem"
      tabIndex={-1}
      onClick={() => {
        close();
        void run();
      }}
      className="block w-full rounded-sm px-2 py-1 text-left hover:bg-hover focus:bg-hover focus:outline-none"
    >
      {label}
    </button>
  );
  return (
    <div
      ref={box}
      popover="manual"
      role="menu"
      aria-label="Item"
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
      className="fixed inset-auto m-0 min-w-44 rounded-lg border border-line bg-card p-1 text-ink shadow-lg outline-none"
    >
      {target.trashed ? (
        entry("Put Back", putBack)
      ) : (
        <>
          {!many && entry("Open", () => open(target.id))}
          {entry(target.archived ? "Put Back into the Library" : "Archive", () =>
            act({ archive: !target.archived }, target.archived ? `${n} put back` : `${n} archived`),
          )}
          {entry("Keep from Agents", () => act({ keep_from_agents: true }, `${n} kept from agents`))}
          <hr className="mx-2 my-1 border-line" />
          {entry(many ? `Move ${n} to the Trash` : "Move to the Trash", trash)}
        </>
      )}
    </div>
  );
}
