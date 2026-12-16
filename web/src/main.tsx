import { QueryClient, QueryClientProvider, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarDays, Image, Inbox, LayoutGrid, PanelLeft, Plus, Search, Settings2, Trash2, X } from "lucide-react";
import { useCallback, useDeferredValue, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";

import "./style.css";
import { type Adding, add, call, fromText, get, localDay, type Overview, Refused } from "./api";
import { ApprovalDialog, SentenceButton } from "./agents";
import { Detail } from "./detail";
import { Button, busy, Empty, IconButton, NoticeHost, size, useNotice } from "./parts";
import { DailyView, type Filters, InboxView, LibraryView, Row, SearchView, SettingsView, TrashView } from "./views";

type View = "library" | "inbox" | "daily" | "trash" | "settings";
const VIEWS: View[] = ["library", "inbox", "daily", "trash", "settings"];

/** The address holds the place: #/daily/2026-12-16 or #/library?item=… */
function readPlace() {
  const [path = "", query = ""] = location.hash.replace(/^#\/?/, "").split("?");
  const [view, day] = path.split("/");
  return {
    view: VIEWS.find((v) => v === view) ?? "library",
    day: day || undefined,
    item: new URLSearchParams(query).get("item") ?? undefined,
  };
}

function usePlace() {
  const [place, setPlace] = useState(readPlace);
  useEffect(() => {
    const update = () => setPlace(readPlace());
    addEventListener("hashchange", update);
    return () => removeEventListener("hashchange", update);
  }, []);
  const go = useCallback((view: View, day?: string, item?: string) => {
    location.hash = `/${view}${day ? `/${day}` : ""}${item ? `?item=${item}` : ""}`;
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
            <Image size={13} />
            Choose Images
            <input
              type="file"
              multiple
              accept="image/png,image/jpeg,image/webp,image/gif,image/tiff"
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

function App() {
  const { view, day, item, go } = usePlace();
  const client = useQueryClient();
  const notice = useNotice();
  const [q, setQ] = useState("");
  const [filters, setFilters] = useState<Filters>({});
  const [sidebar, setSidebar] = useState(true);
  const [adding, setAdding] = useState(false);
  const [dropping, setDropping] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const words = useDeferredValue(q.trim());
  const searching = !!words || Object.values(filters).some(Boolean);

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
    for (const key of ["items", "days", "inbox", "tags"]) client.invalidateQueries({ queryKey: [key] });
  }, [pulse, client]);

  const send = useCallback(
    async (things: Adding[]) => {
      let saved = 0;
      let problem = "";
      for (const thing of things) {
        try {
          await add(thing);
          saved += 1;
        } catch (e) {
          problem = e instanceof Error ? e.message : "Something went wrong.";
        }
      }
      client.invalidateQueries();
      if (problem) notice({ text: saved ? `${saved} saved. Not the rest: ${problem}` : problem, bad: true });
      else if (saved) notice({ text: saved === 1 ? "Saved" : `${saved} items saved` });
    },
    [client, notice],
  );

  useEffect(() => {
    const typing = (e: Event) => e.target instanceof HTMLElement && !!e.target.closest("input, textarea, dialog");
    const take = (data: DataTransfer | null): Adding[] => {
      const files = [...(data?.files ?? [])].filter((f) => f.type.startsWith("image/"));
      if (files.length) return files.map((file) => ({ file }));
      const text = fromText(data?.getData("text/uri-list") || data?.getData("text/plain") || "");
      return text ? [text] : [];
    };
    const paste = (e: ClipboardEvent) => {
      if (!typing(e)) send(take(e.clipboardData));
    };
    const key = (e: KeyboardEvent) => {
      if (e.metaKey && e.key === "k") {
        e.preventDefault();
        field.current?.focus();
        field.current?.select();
      } else if (e.key === "Escape" && !typing(e) && item) go(view, day);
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
      else notice({ text: "Only images, addresses and text can be saved for now.", bad: true });
    };
    const all = [["paste", paste], ["keydown", key], ["dragover", over], ["dragleave", leave], ["drop", drop]] as const;
    for (const [name, run] of all) addEventListener(name, run as EventListener);
    return () => {
      for (const [name, run] of all) removeEventListener(name, run as EventListener);
    };
  }, [send, go, notice, item, view, day]);

  const show = (next: View) => {
    setQ("");
    setFilters({});
    go(next);
  };
  const open = (id: string) => go(view, day, id);

  if (overview.error instanceof Refused && overview.error.code === "sign_in_needed")
    return (
      <Empty title="Sign in to Cerebri">
        Run <code className="rounded-sm bg-field px-1 font-mono">cerebri open</code> in a terminal. It opens this page signed
        in.
      </Empty>
    );

  const body = item ? (
    <Detail
      key={item}
      id={item}
      close={() => go(view, day)}
      open={open}
      findColor={(color) => {
        setQ("");
        setFilters({ color });
        go("library");
      }}
    />
  ) : searching && view !== "settings" ? (
    <SearchView q={words} filters={filters} setFilters={setFilters} open={open} />
  ) : view === "inbox" ? (
    <InboxView open={open} />
  ) : view === "daily" ? (
    <DailyView day={day} setDay={(d) => go("daily", d)} open={open} />
  ) : view === "trash" ? (
    <TrashView />
  ) : view === "settings" ? (
    <SettingsView overview={o} />
  ) : (
    <LibraryView open={open} />
  );

  return (
    <div className="grid h-full grid-cols-[auto_1fr] grid-rows-[36px_1fr_24px]">
      <header
        data-tauri-drag-region
        className="col-span-2 flex items-center gap-2 border-b border-line bg-side px-2.5 [[data-shell=mac]_&]:pl-20"
      >
        <img src="/logo.png" alt="" className="size-5" />
        <span className="font-semibold">Cerebri</span>
        <IconButton label={sidebar ? "Hide the sidebar" : "Show the sidebar"} onClick={() => setSidebar(!sidebar)}>
          <PanelLeft size={15} />
        </IconButton>
        <div className="mx-auto flex h-6.5 w-110 max-w-[50vw] items-center gap-1.5 rounded-md bg-field px-2 focus-within:outline-2 focus-within:outline-accent-fill">
          <Search size={13} className="shrink-0 text-quiet" />
          <input
            ref={field}
            type="text"
            aria-label="Search"
            placeholder="Search titles, text, and words in images"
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
        <IconButton label="Add an image, address or text" onClick={() => setAdding(true)}>
          <Plus size={16} />
        </IconButton>
      </header>

      <nav aria-label="Library" hidden={!sidebar} className="flex w-55 flex-col border-r border-line bg-side p-2 [&[hidden]]:hidden">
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
        <Row icon={<Trash2 size={15} />} count={o?.trashed} on={view === "trash"} onClick={() => show("trash")}>
          Trash
        </Row>
        <span className="flex-1" />
        <Row icon={<Settings2 size={15} />} on={view === "settings"} onClick={() => show("settings")}>
          Settings
        </Row>
      </nav>
      <main className="col-start-2 min-h-0 min-w-0 overflow-y-auto">{body}</main>

      <footer className="col-span-2 flex items-center justify-between border-t border-line bg-side px-2.5 text-small text-quiet">
        <span className="flex items-center gap-1.5">
          <span className={`size-1.5 rounded-full ${overview.isError ? "bg-bad" : "bg-good"}`} />
          {overview.isError ? overview.error.message : "This Mac"}
        </span>
        {o && (
          <span className="tabular-nums">
            {o.items.toLocaleString("en-US")} {o.items === 1 ? "item" : "items"} · {size(o.bytes)}
          </span>
        )}
      </footer>

      {dropping && (
        <div className="pointer-events-none fixed inset-2 z-40 grid place-items-center rounded-lg border-2 border-dashed border-accent-fill bg-accent-fill/10">
          <p className="rounded-md bg-card px-3 py-2 text-title font-medium">Drop to save</p>
        </div>
      )}
      {!!o?.approvals && <ApprovalDialog />}
      {adding && <AddDialog close={() => setAdding(false)} send={send} />}
    </div>
  );
}

async function start() {
  const key = /^#key=([0-9a-f]+)$/.exec(location.hash)?.[1];
  if (key) {
    // Out of the address bar and the history first.
    history.replaceState(null, "", "/");
    await call("POST", "/session", { key }).catch(() => {});
  }
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, refetchOnWindowFocus: true } },
  });
  createRoot(document.getElementById("root")!).render(
    <QueryClientProvider client={client}>
      <NoticeHost>
        <App />
      </NoticeHost>
    </QueryClientProvider>,
  );
}

start();
