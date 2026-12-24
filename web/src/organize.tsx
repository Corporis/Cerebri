import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Archive, ArchiveRestore, EyeOff, FolderPlus, Tag, Trash2, X } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { type Card, type Collection, call, get, type Highlight, problemOf } from "./api";
import { Masonry, useCardList, useSelection } from "./grid";
import { Button, Empty, Group, IconButton, origin, Setting, useNotice } from "./parts";
import { More, useItems } from "./views";

export const useCollections = () =>
  useQuery({ queryKey: ["collections"], queryFn: () => get<Collection[]>("/collections") });

/** Makes a collection, or changes one. */
export function CollectionDialog(props: { old?: Collection; query?: string; close: () => void; made?: (id: string) => void }) {
  const { old } = props;
  const dialog = useRef<HTMLDialogElement>(null);
  const client = useQueryClient();
  const [name, setName] = useState(old?.name ?? "");
  const [smart, setSmart] = useState(!!(old?.query ?? props.query));
  const [query, setQuery] = useState(old?.query ?? props.query ?? "");
  const [problem, setProblem] = useState("");
  useEffect(() => dialog.current?.showModal(), []);
  const save = async () => {
    const what = { name, query: smart ? query : null };
    try {
      if (old) await call("PATCH", `/collections/${old.id}`, what);
      else props.made?.((await call<Collection>("POST", "/collections", what)).id);
      client.invalidateQueries();
      props.close();
    } catch (e) {
      setProblem(problemOf(e));
    }
  };
  return (
    <dialog
      ref={dialog}
      aria-label={old ? "Change the collection" : "New collection"}
      onClose={props.close}
      className="w-90 rounded-lg border border-line bg-ground p-4 text-ink shadow-2xl"
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
        className="space-y-3"
      >
        <h2 className="text-title font-semibold">{old ? "Change Collection" : "New Collection"}</h2>
        <input
          autoFocus
          aria-label="Name"
          placeholder="Name"
          value={name}
          maxLength={100}
          onChange={(e) => setName(e.target.value)}
          className="h-7 w-full rounded-md border border-line bg-card px-2 placeholder:text-quiet"
        />
        {/* A plain one holds what was put into it, so it cannot turn into a smart one. */}
        {!old && (
          <label className="flex items-center gap-2">
            <input type="checkbox" checked={smart} onChange={(e) => setSmart(e.target.checked)} />
            Fill it with the results of a search
          </label>
        )}
        {smart && (
          <input
            aria-label="Search"
            placeholder="tag:rust kind:image atlas"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            className="h-7 w-full rounded-md border border-line bg-card px-2 font-mono text-note placeholder:text-quiet"
          />
        )}
        {problem && <p className="text-note text-bad">{problem}</p>}
        <div className="flex justify-end gap-2">
          <Button onClick={props.close}>Cancel</Button>
          <Button type="submit" primary disabled={!name.trim() || (smart && !query.trim())}>
            {old ? "Save" : "Create"}
          </Button>
        </div>
      </form>
    </dialog>
  );
}

export function CollectionView({ id, open, gone }: { id: string; open: (id: string) => void; gone: () => void }) {
  const all = useCollections();
  const query = useItems({ collection: id });
  const client = useQueryClient();
  const notice = useNotice();
  const [changing, setChanging] = useState(false);
  const [sure, setSure] = useState(false);
  const own = all.data?.find((c) => c.id === id);
  const activate = useCardList(own ? query.cards : [], open);
  if (all.isSuccess && !own) return <Empty title="This collection is gone">Its items are still in the library.</Empty>;
  if (!own) return null;
  const remove = () =>
    call("DELETE", `/collections/${id}`).then(
      () => {
        client.invalidateQueries({ queryKey: ["collections"] });
        gone();
      },
      (e: Error) => notice({ text: e.message, bad: true }),
    );
  return (
    <div className="p-3.5">
      <header className="mb-3 flex items-center gap-2">
        <h1 className="text-title font-semibold">{own.name}</h1>
        {own.query && <code className="truncate rounded-md bg-field px-1.5 font-mono text-note text-quiet">{own.query}</code>}
        <span className="flex-1" />
        {sure ? (
          <>
            <span className="text-note text-quiet">The items stay in the library.</span>
            <Button onClick={() => setSure(false)}>Cancel</Button>
            <Button primary onClick={remove}>
              Remove Collection
            </Button>
          </>
        ) : (
          <>
            <Button onClick={() => setChanging(true)}>Change…</Button>
            <Button onClick={() => setSure(true)}>Remove…</Button>
          </>
        )}
      </header>
      {query.isSuccess && !query.cards.length ? (
        <Empty title="Nothing in this collection">
          {own.query ? "New items that fit the search appear here by themselves." : "Select items anywhere and choose Add to Collection."}
        </Empty>
      ) : (
        <Masonry cards={query.cards} open={activate} />
      )}
      <More query={query} />
      {changing && <CollectionDialog old={own} close={() => setChanging(false)} />}
    </div>
  );
}

export function HighlightsView({ open }: { open: (id: string, mark: string) => void }) {
  const all = useQuery({ queryKey: ["highlights"], queryFn: () => get<(Highlight & { item: Card })[]>("/highlights") });
  if (all.isSuccess && !all.data.length)
    return <Empty title="No highlights yet">Select text in a page, note or PDF and choose a color.</Empty>;
  const groups = Map.groupBy(all.data ?? [], (h) => h.item.id);
  return (
    <div className="mx-auto max-w-180 p-6">
      {[...groups].map(([id, marks]) => (
        <section key={id} className="mb-6">
          <h2 className="font-medium">{marks[0]!.item.title}</h2>
          <p className="mb-2 text-note text-quiet">{origin(marks[0]!.item)}</p>
          {marks.map((h) => (
            <button
              key={h.id}
              type="button"
              onClick={() => open(id, h.id)}
              className="mb-1 flex w-full gap-2.5 rounded-md p-2 text-left hover:bg-hover"
            >
              <Ink color={h.color} />
              <span className="min-w-0">
                <span className="line-clamp-4 break-words">{h.quote}</span>
                {h.note && <span className="mt-0.5 block text-note text-quiet">{h.note}</span>}
              </span>
            </button>
          ))}
        </section>
      ))}
    </div>
  );
}

export const Ink = ({ color }: { color: Highlight["color"] }) => (
  <span
    role="img"
    aria-label={color}
    className="mt-1 size-2.5 shrink-0 rounded-full"
    style={{ background: `var(--ink-${color})` }}
  />
);

/** Acts on `ids` together; `done` runs once it worked. */
export function useBulk(ids: string[], done?: () => void) {
  const client = useQueryClient();
  const notice = useNotice();
  const moving = useRef(false);
  const act = async (action: unknown, said: string, undo?: () => Promise<unknown>) => {
    const bad = (e: Error) => notice({ text: e.message, bad: true });
    try {
      await call("POST", "/bulk", { ids, action });
    } catch (e) {
      return bad(e as Error);
    }
    const again = () => client.invalidateQueries();
    done?.();
    again();
    notice({ text: said, action: undo && { label: "Undo", run: () => void undo().then(again, bad) } });
  };
  const n = `${ids.length} ${ids.length === 1 ? "item" : "items"}`;
  const trash = async () => {
    if (moving.current || !ids.length) return;
    moving.current = true;
    try {
      await act("trash", `${n} moved to the Trash`, async () => {
        for (const id of ids) await call("POST", `/items/${id}/restore`);
      });
    } finally {
      moving.current = false;
    }
  };
  return { act, trash, n };
}

/** What can be done with everything that is selected. */
export function BulkBar({ view, collection }: { view: string; collection?: string }) {
  const { ids, clear } = useSelection();
  const { act, trash, n } = useBulk([...ids], clear);
  const collections = useCollections();
  const [tagging, setTagging] = useState<string | null>(null);
  const [making, setMaking] = useState(false);
  const onDelete = useEffectEvent((e: KeyboardEvent) => {
    if (!ids.size || e.defaultPrevented || e.isComposing || e.repeat || e.altKey || e.shiftKey) return;
    if (e.key !== "Backspace" && e.key !== "Delete") return;
    if (e.target instanceof Element && e.target.closest("input, textarea, select, dialog, [contenteditable]")) return;
    e.preventDefault();
    void trash();
  });
  useEffect(() => {
    window.addEventListener("keydown", onDelete);
    return () => window.removeEventListener("keydown", onDelete);
  }, []);
  if (!ids.size) return null;
  const archived = view === "archive";
  const plain = collections.data?.filter((c) => !c.query) ?? [];
  const here = plain.find((c) => c.id === collection);
  return (
    <div
      role="toolbar"
      aria-label="Selected items"
      className="fixed bottom-9 left-1/2 z-30 flex w-max max-w-[96vw] flex-wrap justify-center -translate-x-1/2 items-center gap-1.5 rounded-lg border border-line bg-card px-2 py-1.5 shadow-lg"
    >
      <IconButton label="Clear the selection" onClick={clear}>
        <X size={14} />
      </IconButton>
      <span className="mr-1 whitespace-nowrap tabular-nums">{n} selected</span>
      {tagging === null ? (
        <IconButton label="Add a tag" onClick={() => setTagging("")}>
          <Tag size={14} />
        </IconButton>
      ) : (
        <input
          autoFocus
          aria-label="Tag for the selected items"
          placeholder="Tag, then Return"
          value={tagging}
          maxLength={100}
          onChange={(e) => setTagging(e.target.value)}
          onBlur={() => setTagging(null)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setTagging(null);
            if (e.key !== "Enter" || e.nativeEvent.isComposing || !tagging.trim()) return;
            act({ add_tags: [tagging] }, `Tag added to ${n}`);
            setTagging(null);
          }}
          className="h-6 w-36 rounded-md bg-field px-2 text-note placeholder:text-quiet"
        />
      )}
      <select
        aria-label="Add to a collection"
        value=""
        onChange={(e) => {
          const to = plain.find((c) => c.id === e.target.value);
          if (to) act({ collect: to.id }, `${n} added to ${to.name}`);
          else setMaking(true);
        }}
        className="h-6 rounded-md bg-field px-1.5 text-note"
      >
        <option value="" disabled>
          Add to Collection
        </option>
        {plain.map((c) => (
          <option key={c.id} value={c.id}>
            {c.name}
          </option>
        ))}
        <option value="new">New Collection…</option>
      </select>
      {here && (
        <Button onClick={() => act({ take_out: here.id }, `${n} taken out of ${here.name}`)}>Take Out</Button>
      )}
      <IconButton
        label={archived ? "Put back into the library" : "Archive"}
        onClick={() => act({ archive: !archived }, archived ? `${n} put back` : `${n} archived`)}
      >
        {archived ? <ArchiveRestore size={14} /> : <Archive size={14} />}
      </IconButton>
      <IconButton label="Keep from agents" onClick={() => act({ keep_from_agents: true }, `${n} kept from agents`)}>
        <EyeOff size={14} />
      </IconButton>
      <Button title="Move to the Trash (Delete)" onClick={trash} className="flex items-center gap-1">
        <Trash2 size={14} /> Delete
      </Button>
      {making && (
        <CollectionDialog close={() => setMaking(false)} made={(id) => act({ collect: id }, `${n} added to the collection`)} />
      )}
    </div>
  );
}

/** The collections of one item. */
export function InCollections({ id, own }: { id: string; own: Collection[] }) {
  const all = useCollections();
  const client = useQueryClient();
  const notice = useNotice();
  const [making, setMaking] = useState(false);
  const act = (action: unknown) =>
    call("POST", "/bulk", { ids: [id], action }).then(
      () => client.invalidateQueries(),
      (e: Error) => notice({ text: e.message, bad: true }),
    );
  const rest = (all.data ?? []).filter((c) => !c.query && !own.some((o) => o.id === c.id));
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {own.map((c) => (
        <span key={c.id} className="flex h-6 items-center gap-1 rounded-md bg-field pr-1 pl-2 text-note">
          {c.name}
          <button
            type="button"
            aria-label={`Take out of ${c.name}`}
            className="rounded-sm text-quiet hover:text-ink"
            onClick={() => act({ take_out: c.id })}
          >
            <X size={12} />
          </button>
        </span>
      ))}
      {rest.length ? (
        <select
          aria-label="Add to a collection"
          value=""
          onChange={(e) => (e.target.value === "new" ? setMaking(true) : act({ collect: e.target.value }))}
          className="h-6 max-w-40 rounded-md px-1 text-note text-quiet hover:bg-hover"
        >
          <option value="" disabled>
            Add to Collection
          </option>
          {rest.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
            </option>
          ))}
          <option value="new">New Collection…</option>
        </select>
      ) : (
        <IconButton label="Add to a new collection" onClick={() => setMaking(true)}>
          <FolderPlus size={14} />
        </IconButton>
      )}
      {making && <CollectionDialog close={() => setMaking(false)} made={(made) => act({ collect: made })} />}
    </div>
  );
}

/* --- Settings ------------------------------------------------------------- */

export function TagSection() {
  const tags = useQuery({ queryKey: ["tags"], queryFn: () => get<{ name: string; count: number }[]>("/tags") });
  const client = useQueryClient();
  const notice = useNotice();
  const rename = (from: string, to: string, merge = false): Promise<void> =>
    call("PATCH", "/tags", { from, to, merge }).then(
      () => {
        client.invalidateQueries();
        notice({ text: merge ? `${from} is now part of ${to}` : "Tag renamed" });
      },
      (e: Error & { code?: string }) =>
        e.code === "tag_exists"
          ? notice({
              text: `There is already a tag ${to}.`,
              action: { label: "Merge Both", run: () => void rename(from, to, true) },
            })
          : notice({ text: e.message, bad: true }),
    );
  if (!tags.data?.length) return null;
  return (
    <Group title="Tags" note="Rename a tag here. Giving it the name of another one offers to merge them.">
      <div className="max-h-70 overflow-y-auto">
        {tags.data.map((t) => (
          <TagRow key={t.name} tag={t} rename={(to) => rename(t.name, to)} />
        ))}
      </div>
    </Group>
  );
}

function TagRow({ tag, rename }: { tag: { name: string; count: number }; rename: (to: string) => void }) {
  const [name, setName] = useState(tag.name);
  return (
    <div className="flex h-8 items-center gap-3">
      <input
        aria-label={`Name of the tag ${tag.name}`}
        value={name}
        maxLength={100}
        onChange={(e) => setName(e.target.value)}
        onBlur={() => {
          if (name.trim() && name.trim() !== tag.name) rename(name.trim());
          setName(tag.name);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
          if (e.key === "Escape") setName(tag.name);
        }}
        className="-ml-1.5 min-w-0 flex-1 rounded-sm px-1.5 py-0.5 hover:bg-hover"
      />
      <span className="text-note text-quiet tabular-nums">{tag.count}</span>
    </div>
  );
}

export function TransferSection() {
  const client = useQueryClient();
  const notice = useNotice();
  const file = useRef<HTMLInputElement>(null);
  const [doing, setDoing] = useState("");
  const run = async (name: string, work: () => Promise<string | undefined>) => {
    setDoing(name);
    try {
      const text = await work();
      if (text) notice({ text });
    } catch (e) {
      notice({ text: (e as Error).message, bad: true });
    }
    setDoing("");
    client.invalidateQueries();
  };
  const lost = (missing: string[]) => (missing.length ? ` ${missing.length} originals are missing from the library folder.` : "");
  return (
    <Group title="Import, export and backup" note="A backup is restored into a temporary place and compared before Cerebri says it is done.">
      <Setting name="Import" detail="Bookmarks from any browser (HTML), or a Karakeep export (JSON)">
        <Button disabled={!!doing} onClick={() => file.current?.click()}>
          {doing === "import" ? "Importing…" : "Choose File…"}
        </Button>
        <input
          ref={file}
          type="file"
          accept=".html,.htm,.json"
          className="hidden"
          onChange={(e) => {
            const chosen = e.target.files?.[0];
            e.target.value = "";
            if (!chosen) return;
            run("import", async () => {
              const r = await call<{ saved: number; already: number; skipped: number }>("POST", "/import", await chosen.text());
              return [`${r.saved} saved`, r.already && `${r.already} were there already`, r.skipped && `${r.skipped} could not be saved`]
                .filter(Boolean)
                .join(", ");
            });
          }}
        />
      </Setting>
      <Setting name="Export" detail="All originals, saved pages, Markdown and JSON, for other programs">
        <Button
          disabled={!!doing}
          onClick={() =>
            run("export", async () => {
              const r = await call<{ items: number; folder: string; missing: string[] } | undefined>("POST", "/export");
              return r && `${r.items} items exported to ${r.folder}.${lost(r.missing)}`;
            })
          }
        >
          {doing === "export" ? "Exporting…" : "Export…"}
        </Button>
      </Setting>
      <Setting name="Back up" detail="A copy that Cerebri can restore with cerebri restore">
        <Button
          disabled={!!doing}
          onClick={() =>
            run("backup", async () => {
              const r = await call<{ items: number; folder: string; missing: string[] } | undefined>("POST", "/backup");
              return r && `${r.items} items backed up and checked in ${r.folder}.${lost(r.missing)}`;
            })
          }
        >
          {doing === "backup" ? "Backing Up…" : "Back Up…"}
        </Button>
      </Setting>
    </Group>
  );
}
