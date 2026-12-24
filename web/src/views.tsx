import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  CircleAlert,
  Clock,
  Copy,
  FolderOpen,
  LoaderCircle,
  Minus,
  RotateCw,
  Undo2,
  X,
} from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { type Card, call, get, localDay, type Overview, type Stage, type State, thumbnailUrl, type Token } from "./api";
import { Masonry, PickCard, Tile, useCardList } from "./grid";
import { menuFor } from "./item-menu";
import { AgentSection } from "./agents";
import { TagSection, TransferSection } from "./organize";
import { ZoteroSection } from "./sources";
import { Button, clock, cx, dayName, Empty, Group, IconButton, Marked, origin, PLACES, Setting, useNotice } from "./parts";

/** The items an answer rests on, and the question. */
export type Related = { ids: string; about: string };
export type Filters = {
  kind?: string;
  from?: string;
  tag?: string;
  client?: string;
  folder?: string;
  color?: string;
  related?: Related;
};

type Found = { items: Card[]; next: number | null };

/** Pages of 60, with the next one fetched as its end comes into view. */
export function useItems(params: Record<string, string | undefined>, enabled = true) {
  const given = Object.entries(params).filter((p): p is [string, string] => !!p[1]);
  const query = useInfiniteQuery({
    queryKey: ["items", ...given.flat()],
    queryFn: ({ pageParam }) =>
      get<Found>(`/items?${new URLSearchParams([...given, ["offset", String(pageParam)]])}`),
    initialPageParam: 0,
    getNextPageParam: (last) => last.next,
    enabled,
    placeholderData: (before) => before,
  });
  const seen = new Set<string>();
  const cards = (query.data?.pages ?? [])
    .flatMap((p) => p.items)
    .filter((c) => !seen.has(c.id) && !!seen.add(c.id));
  return { ...query, cards };
}

export function More({ query }: { query: ReturnType<typeof useItems> }) {
  const end = useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = query;
  useEffect(() => {
    if (!end.current || !hasNextPage || isFetchingNextPage) return;
    const watch = new IntersectionObserver(([e]) => e?.isIntersecting && fetchNextPage(), {
      rootMargin: "800px",
    });
    watch.observe(end.current);
    return () => watch.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);
  return <div ref={end} className="h-px" />;
}

export function LibraryView({ open, archived, addItem }: { addItem: () => void; open: (id: string) => void; archived: boolean }) {
  const query = useItems({ archived: String(archived) });
  const activate = useCardList(query.cards, open);
  if (query.isSuccess && !query.isPlaceholderData && !query.cards.length)
    return archived ? (
      <Empty title="Nothing is archived">Archived items leave the library view. A search still finds them.</Empty>
    ) : (
      <div className="flex h-full flex-col items-center justify-center px-8 pb-8 text-center">
        <img src="/logo.png" alt="" width="60" height="60" draggable={false} />
        <h2 className="mt-4 text-[18px] font-semibold">Your library is empty</h2>
        <p className="mt-1.5 text-quiet">Drop a file here or paste a link, image or text.</p>
        <Button primary className="mt-5 h-8 px-4 font-medium" onClick={addItem}>Add an item</Button>
      </div>
    );
  return (
    <div className="p-3.5">
      <Masonry cards={query.cards} open={activate} />
      <More query={query} />
    </div>
  );
}

export function TrashView() {
  const query = useItems({ trashed: "true" });
  const client = useQueryClient();
  const notice = useNotice();
  const restore = useMutation({
    mutationFn: (id: string) => call("POST", `/items/${id}/restore`),
    onSuccess: () => client.invalidateQueries(),
    onError: (e) => notice({ text: e.message, bad: true }),
  });
  if (query.isSuccess && !query.cards.length)
    return <Empty title="The Trash is empty">Deleted items wait here and can be put back.</Empty>;
  return (
    <ul className="p-3.5">
      {query.cards.map((card) => (
        <li key={card.id} {...menuFor(card)} className="flex items-center gap-3 border-b border-line py-2">
          <Small card={card} />
          <div className="min-w-0 flex-1">
            <p className="truncate font-medium">{card.title}</p>
            <p className="text-note text-quiet">{origin(card)}</p>
          </div>
          <Button onClick={() => restore.mutate(card.id)}>
            <Undo2 size={13} className="mr-1 inline" />
            Put Back
          </Button>
        </li>
      ))}
      <More query={query} />
    </ul>
  );
}

export function Small({ card, large }: { card: Card; large?: boolean }) {
  const box = large ? "h-19 w-28" : "h-10 w-15";
  return card.has_thumbnail ? (
    <img src={thumbnailUrl(card.id)} alt="" className={cx(box, "shrink-0 rounded-sm border border-line object-cover object-left-top")} />
  ) : (
    <div className={cx(box, "shrink-0 overflow-hidden rounded-sm border border-line bg-card p-1 text-[6px] leading-2 text-quiet")}>
      {card.excerpt}
    </div>
  );
}

export function DailyView({ day, setDay, open }: { day?: string; setDay: (d?: string) => void; open: (id: string) => void }) {
  const days = useQuery({ queryKey: ["days"], queryFn: () => get<{ day: string; count: number }[]>("/days") });
  const query = useItems({ daily: "true", day });
  const activate = useCardList(query.isPlaceholderData ? [] : query.cards, open);
  const today = localDay();
  const yesterday = localDay(new Date(Date.now() - 86_400_000));
  const name = (d: string) => (d === today ? "Today" : d === yesterday ? "Yesterday" : dayName(d));
  if (days.isSuccess && !days.data.length)
    return (
      <Empty title="No captures yet">
        Paste a screenshot or drop an image here.
      </Empty>
    );
  const groups = Map.groupBy(query.cards, (c) => c.captured_at.slice(0, 10));
  return (
    <div className="flex h-full">
      <nav aria-label="Days" className="w-50 shrink-0 overflow-y-auto border-r border-line p-2">
        <Row on={!day} onClick={() => setDay(undefined)}>
          All days
        </Row>
        {days.data?.map((d) => (
          <Row key={d.day} on={day === d.day} count={d.count} onClick={() => setDay(d.day)}>
            {name(d.day)}
          </Row>
        ))}
      </nav>
      <div className="min-w-0 flex-1 overflow-y-auto p-4">
        {[...groups].map(([d, cards]) => {
          const count = days.data?.find((x) => x.day === d)?.count ?? cards.length;
          return (
          <section key={d} className="mb-6">
            <header className="mb-2 flex items-baseline gap-2">
              <h2 className="text-title font-semibold">{name(d)}</h2>
              <span className="text-note text-quiet">
                {dayName(d, "long")} · {count} {count === 1 ? "capture" : "captures"}
              </span>
              <Reveal id={cards[0]!.id} label="Show the folder in Finder" />
            </header>
            <div className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3">
              {cards.map((c) => (
                <Tile key={c.id} card={c} open={activate} even />
              ))}
            </div>
          </section>
          );
        })}
        <More query={query} />
      </div>
    </div>
  );
}

/** Gives up a step that has not started. */
export function CancelStep({ id, stage }: { id: string; stage: Stage }) {
  const client = useQueryClient();
  const notice = useNotice();
  if (stage.state !== "waiting") return null;
  return (
    <IconButton
      label={`Do not do this step: ${STEPS[stage.stage]}`}
      className="size-4!"
      onClick={() =>
        call("DELETE", `/items/${id}/stages/${stage.stage}`).then(
          () => client.invalidateQueries(),
          (e: Error) => notice({ text: e.message, bad: true }),
        )
      }
    >
      <X size={11} />
    </IconButton>
  );
}

export function Reveal({ id, label }: { id: string; label: string }) {
  const notice = useNotice();
  return (
    <IconButton
      label={label}
      className="ml-auto"
      onClick={() => call("POST", `/items/${id}/reveal`).catch((e) => notice({ text: e.message, bad: true }))}
    >
      <FolderOpen size={14} />
    </IconButton>
  );
}

export function Row(props: { on?: boolean; count?: number; icon?: ReactNode; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-current={props.on ? "page" : undefined}
      onClick={props.onClick}
      className={cx(
        "flex h-7 w-full items-center gap-2 rounded-sm px-2 text-left",
        props.on ? "bg-accent-soft text-accent" : "hover:bg-hover",
      )}
    >
      {props.icon}
      <span className="min-w-0 flex-1 truncate">{props.children}</span>
      {!!props.count && <span className="text-small text-quiet tabular-nums">{props.count.toLocaleString("en-US")}</span>}
    </button>
  );
}

const KINDS = [
  [undefined, "All"],
  ["link", "Web"],
  ["image", "Images"],
  ["pdf", "PDF"],
  ["text", "Notes"],
  ["file", "Files"],
] as const;

const SINCE = { "Any time": 0, "Last 7 days": 7, "Last 3 months": 92, "Last year": 366 };

function Choice(props: { label: string; value: string; options: [string, string][]; set: (v: string) => void }) {
  return (
    <select
      aria-label={props.label}
      value={props.value}
      onChange={(e) => props.set(e.target.value)}
      className={cx("h-6 max-w-40 rounded-md bg-field px-1.5 text-note", props.value && "text-accent")}
    >
      {props.options.map(([value, text]) => (
        <option key={value} value={value}>
          {text}
        </option>
      ))}
    </select>
  );
}

export function SearchView(props: {
  q: string;
  filters: Filters;
  setFilters: (f: Filters) => void;
  open: (id: string) => void;
  collect: (query: string) => void;
}) {
  const { q, filters, setFilters } = props;
  const { related, ...plain } = filters;
  const query = useItems({ q, ...plain, ids: related?.ids });
  const activate = useCardList(query.isPlaceholderData ? [] : query.cards, props.open);
  const tags = useQuery({ queryKey: ["tags"], queryFn: () => get<{ name: string; count: number }[]>("/tags") });
  const clients = useQuery({ queryKey: ["clients"], queryFn: () => get<string[]>("/clients") });
  const folders = useQuery({ queryKey: ["folders"], queryFn: () => get<string[]>("/folders") });
  // A smart collection is words, so only what can be said in words goes in.
  const quoted = (v: string) => (/\s/.test(v) ? `"${v}"` : v);
  const asQuery = [
    q && Object.values(filters).some(Boolean) ? `(${q})` : q,
    ...(["kind", "tag", "from", "color"] as const).map((k) => filters[k] && `${k}:${quoted(filters[k])}`),
    filters.client && `app:${quoted(filters.client)}`,
  ]
    .filter(Boolean)
    .join(" ");
  const set = (change: Filters) => setFilters({ ...filters, ...change });
  const since = Object.entries(SINCE).map(([name, days]): [string, string] => [
    days ? localDay(new Date(Date.now() - days * 86_400_000)) : "",
    name,
  ]);
  const none = query.isSuccess && !query.isPlaceholderData && !query.cards.length;
  return (
    <div className="flex h-full flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-line px-3.5 py-2">
        {KINDS.map(([kind, name]) => (
          <button
            key={name}
            type="button"
            aria-pressed={filters.kind === kind}
            onClick={() => set({ kind })}
            className={cx(
              "h-6 rounded-md px-2 text-note",
              filters.kind === kind ? "bg-accent-soft text-accent" : "bg-field",
            )}
          >
            {name}
          </button>
        ))}
        <span className="w-2" />
        <Choice label="Time" value={filters.from ?? ""} options={since} set={(v) => set({ from: v || undefined })} />
        {!!tags.data?.length && (
          <Choice
            label="Tag"
            value={filters.tag ?? ""}
            options={[["", "Any tag"], ...tags.data.map((t): [string, string] => [t.name, t.name])]}
            set={(v) => set({ tag: v || undefined })}
          />
        )}
        {(clients.data?.length ?? 0) > 1 && (
          <Choice
            label="Saved by"
            value={filters.client ?? ""}
            options={[["", "Any source"], ...clients.data!.map((c): [string, string] => [c, c.charAt(0).toUpperCase() + c.slice(1)])]}
            set={(v) => set({ client: v || undefined })}
          />
        )}
        {(folders.data?.length ?? 0) > 1 && (
          <Choice
            label="Folder"
            value={filters.folder ?? ""}
            options={[["", "Any folder"], ...folders.data!.map((f): [string, string] => [f, f])]}
            set={(v) => set({ folder: v || undefined })}
          />
        )}
        {related && (
          <button
            type="button"
            aria-label={`Stop showing only what is related to “${related.about}”`}
            onClick={() => set({ related: undefined })}
            className="flex h-6 min-w-0 max-w-80 items-center gap-1.5 rounded-md bg-accent-soft px-2 text-note text-accent"
          >
            <span className="truncate">Related to “{related.about}”</span>
            <X size={12} className="shrink-0" />
          </button>
        )}
        {filters.color && (
          <button
            type="button"
            aria-label={`Stop looking for the color ${filters.color}`}
            onClick={() => set({ color: undefined })}
            className="flex h-6 items-center gap-1.5 rounded-md bg-accent-soft px-2 text-note text-accent"
          >
            <span className="size-3 rounded-full border border-line" style={{ background: filters.color }} />
            {filters.color}
            <X size={12} />
          </button>
        )}
        <span className="flex-1" />
        {asQuery && !filters.folder && !related && (
          <button type="button" className="h-6 px-1 text-note text-accent" onClick={() => props.collect(asQuery)}>
            Save as Collection…
          </button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-2">
        {none && <Empty title="Nothing found">Try fewer or shorter words, or fewer filters.</Empty>}
        {query.cards.map((card) => (
          <div key={card.id} {...menuFor(card)} className="flex items-center gap-2 pl-2">
            <PickCard card={card} />
            <button
              type="button"
              onClick={(e) => activate(e, card.id)}
              className="flex min-w-0 flex-1 gap-3 rounded-md p-2 text-left hover:bg-hover"
            >
              <Small card={card} large />
              <div className="min-w-0 flex-1">
                <p className="truncate font-medium">
                  <Marked text={card.title} query={q} />
                </p>
                <p className="line-clamp-2 break-words text-note text-quiet">
                  <Marked text={card.snippet ?? card.excerpt ?? ""} query={q} />
                </p>
                <p className="mt-1.5 flex items-center gap-1.5 text-small text-quiet">
                  {card.matched_in?.map((place) => (
                    <span key={place} className="rounded-sm bg-field px-1.5 text-ink">
                      {PLACES[place]}
                    </span>
                  ))}
                  {origin(card)}
                </p>
              </div>
            </button>
          </div>
        ))}
        <More query={query} />
      </div>
    </div>
  );
}

const STEPS: Record<Stage["stage"], string> = {
  page: "Page",
  snapshot: "Snapshot",
  text: "Text",
  thumbnail: "Preview",
  properties: "Colors",
  hash: "Fingerprint",
  understanding: "Description",
};

const STATES: Record<State, { icon: typeof Check; tone: string; name: string }> = {
  done: { icon: Check, tone: "text-good", name: "done" },
  running: { icon: LoaderCircle, tone: "text-accent", name: "in progress" },
  waiting: { icon: Clock, tone: "text-quiet", name: "waiting" },
  failed: { icon: CircleAlert, tone: "text-bad", name: "failed" },
  skipped: { icon: Minus, tone: "text-quiet", name: "skipped" },
  cancelled: { icon: X, tone: "text-quiet", name: "cancelled" },
};

export function Step({ stage }: { stage: Stage }) {
  const { icon: Icon, tone, name } = STATES[stage.state];
  return (
    <span className={cx("flex items-center gap-1 text-note", tone)} title={stage.error ?? `${STEPS[stage.stage]}: ${name}`}>
      <Icon size={13} className={cx(stage.state === "running" && "animate-spin")} aria-label={name} />
      {STEPS[stage.stage]}
    </span>
  );
}

export function useRetry() {
  const client = useQueryClient();
  const notice = useNotice();
  return useMutation({
    mutationFn: async (card: Card) => {
      for (const s of card.stages ?? [])
        if (s.state === "failed" || s.state === "cancelled" || (s.state === "waiting" && s.error))
          await call("POST", `/items/${card.id}/stages/${s.stage}`);
    },
    onSettled: () => client.invalidateQueries(),
    onError: (e) => notice({ text: e.message, bad: true }),
  });
}

export function InboxView({ open }: { open: (id: string) => void }) {
  const inbox = useQuery({
    queryKey: ["inbox"],
    queryFn: () => get<Card[]>("/inbox"),
    refetchInterval: (q) =>
      q.state.data?.some((c) => c.stages?.some((s) => s.state === "waiting" || s.state === "running")) ? 1000 : 10_000,
  });
  const retry = useRetry();
  const has = (card: Card, ...states: State[]) => !!card.stages?.some((s) => states.includes(s.state));
  const groups = Map.groupBy(inbox.data ?? [], (c) =>
    has(c, "failed")
      ? "Needs attention"
      : !has(c, "waiting", "running")
        ? "Just finished"
        : c.stages?.some((s) => s.stage !== "understanding" && (s.state === "waiting" || s.state === "running"))
          ? "In progress"
          : "Waiting for an agent",
  );
  const activate = useCardList([...groups.values()].flat(), open);
  if (inbox.isSuccess && !inbox.data.length)
    return <Empty title="Nothing in the Inbox">New items show here while their text is read.</Empty>;
  return (
    <div className="p-3.5">
      {[...groups].map(([name, cards]) => (
        <section key={name} className="mb-5">
          <header className="mb-1 flex h-6 items-center justify-between text-note text-quiet">
            <h2 className="font-medium">{name}</h2>
            {name === "Needs attention" && cards.length > 1 && (
              <button
                type="button"
                className="text-accent"
                disabled={retry.isPending}
                onClick={() => cards.forEach((card) => retry.mutate(card))}
              >
                Try All Again
              </button>
            )}
          </header>
          <ul>
            {cards.map((card) => {
              const problem = card.stages?.find((s) => s.error && s.state !== "skipped");
              return (
                <li
                  key={card.id}
                  {...menuFor(card)}
                  className={cx(
                    "flex items-center gap-3 border-b border-line px-2 py-2",
                    has(card, "failed") && "rounded-md border-transparent bg-bad-soft",
                  )}
                >
                  <PickCard card={card} />
                  <button type="button" className="flex min-w-0 flex-1 items-center gap-3 text-left" onClick={(e) => activate(e, card.id)}>
                    <Small card={card} />
                    <span className="min-w-0">
                      <span className="block truncate font-medium">{card.title}</span>
                      <span className="block truncate text-note text-quiet">
                        {problem ? `${problem.error} The item itself is saved.` : `${origin(card)}, ${clock(card.captured_at)}`}
                      </span>
                    </span>
                  </button>
                  <span className="flex shrink-0 gap-4">
                    <span className="flex items-center gap-1 text-note text-good">
                      <Check size={13} aria-hidden />
                      Saved
                    </span>
                    {card.stages
                      ?.filter((s) => s.stage === "text" || s.stage === "page" || s.stage === "understanding" || s.state !== "done")
                      .map((s) => <Step key={s.stage} stage={s} />)}
                  </span>
                  {problem ? (
                    <IconButton label="Try again" onClick={() => retry.mutate(card)}>
                      <RotateCw size={14} />
                    </IconButton>
                  ) : (
                    <span className="w-6" />
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}

const PERMISSIONS: Record<string, { name: string; detail: string; scopes: string[] }> = {
  add: { name: "Only add items", detail: "Can only add items", scopes: ["items:write"] },
  read: { name: "Search and read text", detail: "Can search and read text, not images", scopes: ["items:read"] },
  both: { name: "Add, search and read", detail: "Can add items, search and read text", scopes: ["items:write", "items:read"] },
};

function may(token: Token): string {
  const same = (scopes: string[]) => scopes.length === token.scopes.length && scopes.every((s) => token.scopes.includes(s));
  if (token.scopes.includes("tasks:work")) return "Can search, read text, suggest, and ask to see an image";
  return Object.values(PERMISSIONS).find((p) => same(p.scopes))?.detail ?? token.scopes.join(", ");
}

export function SettingsView({ overview }: { overview?: Overview }) {
  const client = useQueryClient();
  const notice = useNotice();
  const tokens = useQuery({ queryKey: ["tokens"], queryFn: () => get<Token[]>("/tokens") });
  const [name, setName] = useState("");
  const [permission, setPermission] = useState("add");
  const [secret, setSecret] = useState<string | null>(null);
  const bad = (e: Error) => notice({ text: e.message, bad: true });
  const changed = () => client.invalidateQueries({ queryKey: ["tokens"] });
  const create = useMutation({
    mutationFn: () => call<{ token: string }>("POST", "/tokens", { name, scopes: PERMISSIONS[permission]!.scopes }),
    onSuccess: (made) => {
      setSecret(made.token);
      changed();
    },
    onError: bad,
  });
  const revoke = useMutation({
    mutationFn: (id: string) => call("DELETE", `/tokens/${id}`),
    onSuccess: changed,
    onError: bad,
  });
  const rebuild = useMutation({
    mutationFn: () => call<{ items: number }>("POST", "/rebuild-index"),
    onSuccess: (r) => notice({ text: `The search index was rebuilt from ${r.items} items.` }),
    onError: bad,
  });
  const reread = useMutation({
    mutationFn: () => call<{ items: number }>("POST", "/rerun/text"),
    onSuccess: (r) => {
      notice({ text: `${r.items} images are being read again.` });
      client.invalidateQueries();
    },
    onError: bad,
  });
  const used = (t: Token) => (t.last_used_at ? `Last used ${dayName(localDay(new Date(t.last_used_at)))}` : "Never used");
  return (
    <div className="mx-auto max-w-150 p-6">
      <AgentSection waiting={overview?.for_agents ?? 0} />
      <details>
      <summary className="cursor-pointer py-3">Developer API</summary>
      <Group title="Local service" note="Only apps on this Mac can connect.">
        <Setting name="Address">
          <code className="select-all font-mono text-note">{location.origin}</code>
        </Setting>
      </Group>
      {!!tokens.data?.length && (
        <Group title="Connected apps">
          {tokens.data.map((t) => (
            <Setting key={t.id} name={t.name} detail={`${may(t)} · ${used(t)}`}>
              <Button onClick={() => revoke.mutate(t.id)}>Revoke</Button>
            </Setting>
          ))}
        </Group>
      )}
      <Group
        title="Create API token"
        note="The token is shown once. Copy Connection puts it and the address on the clipboard."
      >
        {secret ? (
          <div className="flex items-center gap-2 py-2.5">
            <code className="min-w-0 flex-1 select-all break-all font-mono text-note">{secret}</code>
            <IconButton
              label="Copy the token"
              onClick={() => navigator.clipboard.writeText(secret).then(() => notice({ text: "Token copied" }), bad)}
            >
              <Copy size={14} />
            </IconButton>
            <Button
              primary
              title="The address and the token together"
              onClick={() =>
                navigator.clipboard
                  .writeText(`${location.origin}#token=${secret}`)
                  .then(() => notice({ text: "Connection copied." }), bad)
              }
            >
              Copy Connection
            </Button>
            <Button onClick={() => setSecret(null)}>Done</Button>
          </div>
        ) : (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              create.mutate();
            }}
            className="divide-y divide-line"
          >
            <Setting name="Name">
              <input
                aria-label="Name"
                value={name}
                maxLength={100}
                onChange={(e) => setName(e.target.value)}
                className="w-60 rounded-sm px-1.5 py-0.5 text-right hover:bg-hover"
              />
            </Setting>
            <Setting name="Permission">
              <select
                aria-label="Permission"
                value={permission}
                onChange={(e) => setPermission(e.target.value)}
                className="h-6 rounded-md bg-field px-1.5"
              >
                {Object.entries(PERMISSIONS).map(([key, p]) => (
                  <option key={key} value={key}>
                    {p.name}
                  </option>
                ))}
              </select>
            </Setting>
            <div className="flex justify-end py-2.5">
              <Button type="submit" primary disabled={!name.trim() || create.isPending}>
                Create Token
              </Button>
            </div>
          </form>
        )}
      </Group>
      </details>
      <TagSection />
      <ZoteroSection />
      <TransferSection />
      <Group title="Storage" note="Your originals are ordinary files. Nothing in this folder is changed after it is saved.">
        <Setting name="Files">
          <code className="truncate font-mono text-note">{overview?.root}</code>
        </Setting>
        <Setting name="Text in images" detail="Read all images again, for example after a new version of macOS.">
          <Button disabled={reread.isPending} onClick={() => reread.mutate()}>
            Read Again
          </Button>
        </Setting>
        <Setting name="Search index" detail="Made from the library. Rebuild it if a search misses something.">
          <Button disabled={rebuild.isPending} onClick={() => rebuild.mutate()}>
            Rebuild
          </Button>
        </Setting>
      </Group>
      <p className="px-1 text-note text-quiet">Cerebri {overview?.version}</p>
    </div>
  );
}
