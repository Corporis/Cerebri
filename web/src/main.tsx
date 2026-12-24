import { QueryClient, QueryClientProvider, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Archive,
  CalendarDays,
  ListChecks,
  File,
  FolderClosed,
  FolderSearch,
  Highlighter,
  Inbox,
  LayoutGrid,
  PanelLeft,
  Plus,
  Search,
  Settings2,
  Trash2,
  X,
} from "lucide-react";
import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";

import "./style.css";
import { type Adding, add, call, fromText, get, localDay, type Overview, pastedFrom, type PastedFrom, problemOf, Refused } from "./api";
import { ApprovalDialog, SentenceButton } from "./agents";
import { ChatBox } from "./chat";
import { Detail } from "./detail";
import { Picked } from "./grid";
import { useItemMenu } from "./item-menu";
import { keepKeysOutOfText } from "./keys";
import { BulkBar, CollectionDialog, CollectionView, HighlightsView, useCollections } from "./organize";
import { Button, busy, cx, Empty, IconButton, NoticeHost, size, useNotice } from "./parts";
import { DailyView, type Filters, InboxView, LibraryView, Row, SearchView, SettingsView, TrashView } from "./views";

const VIEWS = ["library", "inbox", "daily", "highlights", "archive", "collection", "trash", "settings"] as const;
type View = (typeof VIEWS)[number];
const titles: Record<View, string> = {
  library: "Library", inbox: "Inbox", daily: "Daily captures", highlights: "Highlights",
  archive: "Archive", collection: "Collection", trash: "Trash", settings: "Settings",
};

/** The address holds the place: #/daily/2026-12-16, #/collection/4f… or #/library?item=…&mark=… */
function readPlace() {
  const [path = "", query = ""] = location.hash.replace(/^#\/?/, "").split("?");
  const [view, day] = path.split("/");
  return {
    view: VIEWS.find((v) => v === view) ?? "library",
    day: day || undefined,
    item: new URLSearchParams(query).get("item") ?? undefined,
    mark: new URLSearchParams(query).get("mark") ?? undefined,
    /** A search to start with: #/library?q=… */
    q: new URLSearchParams(query).get("q") ?? undefined,
  };
}

function usePlace() {
  const [place, setPlace] = useState(readPlace);
  useEffect(() => {
    const update = () => setPlace(readPlace());
    addEventListener("hashchange", update);
    return () => removeEventListener("hashchange", update);
  }, []);
  const go = useCallback((view: View, day?: string, item?: string, mark?: string) => {
    location.hash = `/${view}${day ? `/${day}` : ""}${item ? `?item=${item}` : ""}${mark ? `&mark=${mark}` : ""}`;
  }, []);
  return { ...place, go };
}

function AddDialog({ close, send }: { close: () => void; send: (things: Adding[]) => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState("");
  const what = fromText(text);
  useEffect(() => dialog.current?.showModal(), []);
  return (
    <dialog
      ref={dialog}
      aria-label="Add to Cerebri"
      onClose={close}
      className="w-110 rounded-lg border border-line bg-ground p-4 text-ink shadow-2xl"
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (what) send([what]);
          close();
        }}
      >
        <textarea
          autoFocus
          aria-label="An address or a text"
          placeholder="An address or a text"
          rows={5}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && e.metaKey) e.currentTarget.form?.requestSubmit();
          }}
          className="w-full resize-none rounded-md border border-line bg-card p-2.5 placeholder:text-quiet"
        />
        <div className="mt-3 flex items-center gap-2">
          <label className="flex h-6 cursor-pointer items-center gap-1.5 rounded-md bg-field px-2.5 focus-within:outline-2">
            <File size={13} />
            Choose Files
            <input
              type="file"
              multiple
              className="sr-only"
              onChange={(e) => {
                send([...(e.target.files ?? [])].map((file) => ({ file })));
                close();
              }}
            />
          </label>
          <span className="flex-1" />
          <Button onClick={close}>Cancel</Button>
          <Button type="submit" primary disabled={!what}>
            {what && "url" in what ? "Save Link" : "Save Text"}
          </Button>
        </div>
      </form>
    </dialog>
  );
}

declare global {
  interface Window {
    cerebriShell?: "library" | "settings";
    ipc?: { postMessage: (message: string) => void };
  }
}

function titlebar(event: React.MouseEvent) {
  if (event.button !== 0 || (event.target as Element).closest("button, input, .search-field")) return;
  window.ipc?.postMessage(event.detail === 2 ? "zoom" : "drag");
}

function App() {
  const { view, day, item, mark, q: asked, go } = usePlace();
  const client = useQueryClient();
  const notice = useNotice();
  const [q, setQ] = useState(asked ?? "");
  const [filters, setFilters] = useState<Filters>({});
  const [sidebar, setSidebar] = useState(true);
  const [adding, setAdding] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [collecting, setCollecting] = useState<{ query?: string } | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const collections = useCollections();
  const order = useRef<string[]>([]);
  const anchor = useRef<string | null>(null);
  const selection = useMemo(
    () => ({
      ids: picked,
      register: (ids: string[]) => {
        order.current = ids;
        if (!picked.size) return;
        const visible = new Set(ids);
        const kept = [...picked].filter((id) => visible.has(id));
        if (kept.length !== picked.size) setPicked(new Set(kept));
      },
      toggle: (id: string, range: boolean) => {
        const list = order.current;
        const end = list.indexOf(id);
        if (end < 0) return;
        const start = range && anchor.current ? list.indexOf(anchor.current) : -1;
        const next = new Set(picked);
        if (start >= 0) {
          for (const key of list.slice(Math.min(start, end), Math.max(start, end) + 1)) next.add(key);
        } else {
          if (!next.delete(id)) next.add(id);
          anchor.current = next.has(id) ? id : null;
        }
        setPicked(next);
      },
      selectAll: () => {
        anchor.current = order.current[0] ?? null;
        setPicked(new Set(order.current));
      },
      clear: () => {
        anchor.current = null;
        setPicked(new Set());
      },
    }),
    [picked],
  );
  const field = useRef<HTMLInputElement>(null);
  const words = useDeferredValue(q.trim());
  const searching = !!words || Object.values(filters).some(Boolean);

  const selectable = !item && view !== "settings" && (searching || (view !== "trash" && view !== "highlights"));
  const overview = useQuery({
    queryKey: ["overview"],
    queryFn: () => get<Overview>(`/overview?today=${localDay()}`),
    refetchInterval: (query) => (busy(query.state.data) ? 1000 : 3000),
  });
  const o = overview.data;
  // Captures arrive from other apps, so the lists follow the counts.
  const pulse = o && `${o.items}-${o.in_progress}-${o.needs_attention}-${o.for_agents}-${o.trashed}`;
  useEffect(() => {
    if (!pulse) return;
    for (const key of ["items", "days", "inbox", "tags", "collections"]) client.invalidateQueries({ queryKey: [key] });
  }, [pulse, client]);

  const send = useCallback(
    async (things: Adding[], from: PastedFrom | null = null) => {
      let saved = 0;
      let problem = "";
      for (const thing of things) {
        try {
          await add(thing, false, from);
          saved += 1;
        } catch (e) {
          if (e instanceof Refused && e.code === "already_saved" && things.length === 1) {
            const before = e.item;
            return notice({
              text: "This address is already in your library.",
              action: { label: "Open", run: () => go("library", undefined, before) },
              second: {
                label: "Save Again",
                run: () =>
                  void add(thing, true, from).then(
                    () => client.invalidateQueries(),
                    (e: Error) => notice({ text: e.message, bad: true }),
                  ),
              },
            });
          }
          problem = problemOf(e);
        }
      }
      client.invalidateQueries();
      if (problem) notice({ text: saved ? `${saved} saved. Not the rest: ${problem}` : problem, bad: true });
      else if (saved) notice({ text: saved === 1 ? "Saved" : `${saved} items saved` });
    },
    [client, notice, go],
  );

  useEffect(() => {
    if (window.cerebriShell === "settings") return;
    const typing = (e: Event) => e.target instanceof HTMLElement && !!e.target.closest("input, textarea, select, dialog, [contenteditable]");
    const take = (data: DataTransfer | null): Adding[] => {
      const files = [...(data?.files ?? [])];
      if (files.length) return files.map((file) => ({ file }));
      const text = fromText(data?.getData("text/uri-list") || data?.getData("text/plain") || "");
      return text ? [text] : [];
    };
    const paste = (e: ClipboardEvent) => {
      if (typing(e)) return;
      // Read now: the clipboard's data are gone once the event is over.
      const things = take(e.clipboardData);
      void pastedFrom().then((from) => send(things, from));
    };
    const key = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      if (selectable && !typing(e) && (e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
        e.preventDefault();
        selection.selectAll();
      } else if (e.metaKey && e.key === "k") {
        e.preventDefault();
        field.current?.focus();
        field.current?.select();
      } else if (e.key === "Escape" && !typing(e)) {
        if (item) go(view, day);
        else selection.clear();
      }
    };
    const over = (e: DragEvent) => {
      e.preventDefault();
      setDropping(true);
    };
    const leave = (e: DragEvent) => {
      if (!e.relatedTarget) setDropping(false);
    };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      setDropping(false);
      const things = take(e.dataTransfer);
      if (things.length) send(things);
      else notice({ text: "There is nothing in this to save.", bad: true });
    };
    const all = [["paste", paste], ["keydown", key], ["dragover", over], ["dragleave", leave], ["drop", drop]] as const;
    for (const [name, run] of all) addEventListener(name, run as EventListener);
    return () => {
      for (const [name, run] of all) removeEventListener(name, run as EventListener);
    };
  }, [send, go, notice, item, view, day, selection, selectable]);
  // A selection that is out of sight would be a trap.
  useEffect(() => {
    anchor.current = null;
    setPicked(new Set());
  }, [view, day, words, filters, item]);

  const show = (next: View, id?: string) => {
    setQ("");
    setFilters({});
    go(next, id);
  };
  const open = (id: string) => go(view, day, id);
  const { menu, onContextMenu } = useItemMenu(open);

  if (overview.error instanceof Refused && overview.error.code === "sign_in_needed")
    return (
      <Empty title="Sign in to Cerebri">
        Run <code className="rounded-sm bg-field px-1 font-mono">cerebri open</code> in a terminal. It opens this page signed
        in.
      </Empty>
    );

  if (window.cerebriShell === "settings")
    return <div className="flex h-full flex-col bg-ground">
      <header className="native-bar shrink-0 justify-center border-b border-line" onMouseDown={titlebar}>Settings</header>
      <main className="min-h-0 flex-1 overflow-y-auto"><SettingsView overview={o} /></main>
    </div>;

  const chat = view !== "settings" && view !== "trash" && !picked.size;
  const title = searching ? "Search" : view === "collection"
    ? collections.data?.find((c) => c.id === day)?.name ?? titles.collection
    : titles[view];
  const body = item ? (
    <Detail
      key={item}
      id={item}
      mark={mark}
      close={() => go(view, day)}
      open={open}
      findColor={(color) => {
        setQ("");
        setFilters({ color });
        go("library");
      }}
    />
  ) : searching && view !== "settings" ? (
    <SearchView q={words} filters={filters} setFilters={setFilters} open={open} collect={(query) => setCollecting({ query })} />
  ) : view === "inbox" ? (
    <InboxView open={open} />
  ) : view === "daily" ? (
    <DailyView day={day} setDay={(d) => go("daily", d)} open={open} />
  ) : view === "highlights" ? (
    <HighlightsView open={(id, mark) => go(view, day, id, mark)} />
  ) : view === "collection" && day ? (
    <CollectionView key={day} id={day} open={open} gone={() => go("library")} />
  ) : view === "trash" ? (
    <TrashView />
  ) : view === "settings" ? (
    <SettingsView overview={o} />
  ) : (
    <LibraryView addItem={() => setAdding(true)} key={view} open={open} archived={view === "archive"} />
  );

  return (
    <Picked value={selection}>
    <div data-sidebar={sidebar} className="workspace grid h-full grid-cols-[auto_1fr] grid-rows-[36px_1fr_24px]">
      <header
        onMouseDown={window.cerebriShell ? titlebar : undefined}
        className="col-span-2 flex items-center gap-2 border-b border-line bg-side px-2.5"
      >
        {!window.cerebriShell && <>
          <img src="/logo.png" alt="" className="size-5" />
          <span className="font-semibold">Cerebri</span>
        </>}
        <IconButton label={sidebar ? "Hide the sidebar" : "Show the sidebar"} onClick={() => setSidebar(!sidebar)}>
          <PanelLeft size={15} />
        </IconButton>
        {window.cerebriShell && <h1 className="min-w-0 flex-1 truncate text-title font-semibold">{title}</h1>}
        <div className="search-field mx-auto flex h-6.5 w-110 max-w-[50vw] items-center gap-1.5 rounded-md bg-field px-2 focus-within:outline-2 focus-within:outline-accent-fill">
          <Search size={13} className="shrink-0 text-quiet" />
          <input
            ref={field}
            type="text"
            aria-label="Search"
            placeholder="Search library"
            value={q}
            onChange={(e) => {
              setQ(e.target.value);
              if (item || view === "settings") go(view === "settings" ? "library" : view, day);
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                setQ("");
                e.currentTarget.blur();
              }
            }}
            className="min-w-0 flex-1 outline-none placeholder:text-quiet"
          />
          <SentenceButton text={q} set={setQ} />
          {q ? (
            <button type="button" aria-label="Clear the search" onClick={() => setQ("")} className="text-quiet hover:text-ink">
              <X size={13} />
            </button>
          ) : (
            <kbd className="font-sans text-small text-quiet">⌘K</kbd>
          )}
        </div>
        {selectable && (
          <IconButton label="Select all loaded items (⌘A)" onClick={selection.selectAll}>
            <ListChecks size={16} />
          </IconButton>
        )}
        <IconButton label="Add a file, address or text" onClick={() => setAdding(true)}>
          <Plus size={16} />
        </IconButton>
      </header>

      <nav aria-label="Library" hidden={!sidebar} className="flex w-55 flex-col border-r border-line bg-side p-2 [&[hidden]]:hidden">
        {window.cerebriShell && <div className="native-bar" onMouseDown={titlebar}>
          <img src="/logo.png" alt="" draggable={false} width="20" height="20" />Cerebri
        </div>}
        <Row icon={<LayoutGrid size={15} />} count={o?.items} on={view === "library"} onClick={() => show("library")}>
          Library
        </Row>
        <Row
          icon={<Inbox size={15} />}
          count={o && o.in_progress + o.needs_attention + o.for_agents}
          on={view === "inbox"}
          onClick={() => show("inbox")}
        >
          Inbox
        </Row>
        <Row icon={<CalendarDays size={15} />} count={o?.captures_today} on={view === "daily"} onClick={() => show("daily")}>
          Daily captures
        </Row>
        <Row icon={<Highlighter size={15} />} on={view === "highlights"} onClick={() => show("highlights")}>
          Highlights
        </Row>
        <Row icon={<Archive size={15} />} on={view === "archive"} onClick={() => show("archive")}>
          Archive
        </Row>
        <Row icon={<Trash2 size={15} />} count={o?.trashed} on={view === "trash"} onClick={() => show("trash")}>
          Trash
        </Row>
        <header className="mt-4 flex h-6 shrink-0 items-center justify-between pl-2 text-note text-quiet">
          <h2>Collections</h2>
          <IconButton label="New collection" onClick={() => setCollecting({})}>
            <Plus size={14} />
          </IconButton>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto">
          {collections.data?.map((c) => (
            <Row
              key={c.id}
              icon={c.query ? <FolderSearch size={15} /> : <FolderClosed size={15} />}
              count={c.count ?? undefined}
              on={view === "collection" && day === c.id}
              onClick={() => show("collection", c.id)}
            >
              {c.name}
            </Row>
          ))}
        </div>
        {window.cerebriShell ? (
          <div className="flex shrink-0 items-center gap-2 border-t border-line px-1 pt-2 text-note text-quiet">
            <span className={`size-1.5 shrink-0 rounded-full ${overview.isError ? "bg-bad" : "bg-good"}`} />
            <span className="min-w-0 flex-1 truncate" title={overview.error?.message}>
              {overview.isError ? overview.error.message : o ? `${o.items.toLocaleString("en-US")} ${o.items === 1 ? "item" : "items"} · ${size(o.bytes)}` : "This Mac"}
            </span>
            <IconButton label="Settings" onClick={() => window.ipc?.postMessage("settings")}><Settings2 size={16} /></IconButton>
          </div>
        ) : <Row icon={<Settings2 size={15} />} on={view === "settings"} onClick={() => show("settings")}>
          Settings
        </Row>}
      </nav>
      <main
        className={cx("col-start-2 row-start-2 min-h-0 min-w-0 overflow-y-auto", chat && !item && "pb-16")}
        onContextMenu={onContextMenu}
      >
        {body}
        {menu}
      </main>
      {/* Hidden, not gone, while items are selected: the conversation stays. */}
      <div
        hidden={!chat}
        className={cx(
          "pointer-events-none z-20 col-start-2 row-start-2 flex min-h-0 min-w-0 flex-col items-center justify-end px-4 pt-12 pb-4 [&[hidden]]:hidden",
          // Beside the details of an item, not over them.
          item && "lg:pr-74",
        )}
      >
        <ChatBox
          item={item}
          related={filters.related?.ids}
          relate={(related) => {
            setQ("");
            setFilters({ related });
            if (item) go(view, day);
          }}
          settings={() => (window.cerebriShell ? window.ipc?.postMessage("settings") : show("settings"))}
        />
      </div>

      {!window.cerebriShell && <footer className="col-span-2 flex items-center justify-between border-t border-line bg-side px-2.5 text-small text-quiet">
        <span className="flex items-center gap-1.5">
          <span className={`size-1.5 rounded-full ${overview.isError ? "bg-bad" : "bg-good"}`} />
          {overview.isError ? overview.error.message : "This Mac"}
        </span>
        {o && (
          <span className="tabular-nums">
            {o.items.toLocaleString("en-US")} {o.items === 1 ? "item" : "items"} · {size(o.bytes)}
          </span>
        )}
      </footer>}

      {dropping && (
        <div className="pointer-events-none fixed inset-2 z-40 grid place-items-center rounded-lg border-2 border-dashed border-accent-fill bg-accent-fill/10">
          <p className="rounded-md bg-card px-3 py-2 text-title font-medium">Drop to save</p>
        </div>
      )}
      {!!o?.approvals && <ApprovalDialog />}
      {adding && <AddDialog close={() => setAdding(false)} send={send} />}
      {collecting && (
        <CollectionDialog query={collecting.query} close={() => setCollecting(null)} made={(id) => show("collection", id)} />
      )}
      {!item && <BulkBar view={view} collection={view === "collection" ? day : undefined} />}
    </div>
    </Picked>
  );
}

async function start() {
  if (window.cerebriShell) document.documentElement.dataset.shell = "mac";
  // #key=…, or #key=…&to=/settings to land somewhere: a link an agent or a
  // script can open signed in, at the view it wants.
  const signIn = /^#key=([0-9a-f]+)(?:&to=(\/[^#]*))?$/.exec(location.hash);
  if (signIn) {
    const [, key, to] = signIn;
    // Out of the address bar and the history first.
    history.replaceState(null, "", to ? `/#${to}` : "/");
    await call("POST", "/session", { key }).catch(() => {});
  }
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, refetchOnWindowFocus: true } },
  });
  keepKeysOutOfText();
  createRoot(document.getElementById("root")!).render(
    <QueryClientProvider client={client}>
      <NoticeHost>
        <App />
      </NoticeHost>
    </QueryClientProvider>,
  );
}

start();
