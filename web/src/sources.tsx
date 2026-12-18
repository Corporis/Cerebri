import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, ExternalLink } from "lucide-react";

import { call, get, type Level, localDay, type Provenance, type Work, type WorkCount, type ZoteroSettings, type ZoteroSync } from "./api";
import { Masonry } from "./grid";
import { Button, cx, dayName, Empty, Group, IconButton, Setting, Switch, useNotice } from "./parts";
import { More, useItems } from "./views";

/** How sure Cerebri is, in words the user reads at a glance (spec/provenance.md). */
const LEVELS: Record<Level, { name: string; detail: string; tone: string }> = {
  captured: { name: "Captured", detail: "Seen by the app that saved it", tone: "bg-accent-soft text-accent" },
  synced: { name: "From Zotero", detail: "As Zotero has it", tone: "bg-accent-soft text-accent" },
  matched: { name: "Matched", detail: "Found by Cerebri from what was seen", tone: "bg-field text-ink" },
  guessed: { name: "Guess", detail: "Inferred from the content; not confirmed", tone: "bg-bad-soft text-bad" },
};

const BY: Record<string, string> = {
  client: "the app that saved it",
  page_meta: "the page's own citation tags",
};

export function LevelBadge({ level, confirmed }: { level: Level; confirmed?: boolean }) {
  const l = LEVELS[level];
  return (
    <span title={l.detail} className={cx("rounded-sm px-1.5 py-px text-small font-medium", l.tone)}>
      {confirmed && level === "guessed" ? "Confirmed" : l.name}
    </span>
  );
}

export function workLine(work: Work) {
  const first = work.authors[0]?.split(", ")[0];
  const who = first && (work.authors.length > 1 ? `${first} et al.` : first);
  return [who, work.year].filter(Boolean).join(", ");
}

const host = (url: string) => {
  try {
    return new URL(url).host.replace(/^www\./, "");
  } catch {
    return url;
  }
};

/** The Source part of an item: the paper, the place in it, and the way back. */
export function SourceFacts({ id, p }: { id: string; p: Provenance }) {
  const notice = useNotice();
  const open = () => call("POST", `/items/${id}/open-source`).catch((e: Error) => notice({ text: e.message, bad: true }));
  const where = p.document?.startsWith("zotero:") ? "Zotero" : p.document ? "File" : p.url ? host(p.url) : null;
  return (
    <div className="mb-1.5 space-y-1">
      <div className="flex items-center gap-1.5">
        <LevelBadge level={p.level} confirmed={p.confirmed} />
        {p.by !== "zotero" && <span className="truncate text-small text-quiet">by {BY[p.by] ?? p.by}</span>}
      </div>
      {p.work && (
        <div>
          {p.work.title && <p className="font-medium">{p.work.title}</p>}
          <p className="text-quiet">
            {[workLine(p.work), p.work.doi && `doi:${p.work.doi}`, p.work.arxiv && `arXiv:${p.work.arxiv}`]
              .filter(Boolean)
              .join(" · ")}
          </p>
        </div>
      )}
      {(where || p.page != null) && (
        <p className="text-quiet">{[where, p.page != null && `page ${p.page + 1}`].filter(Boolean).join(" · ")}</p>
      )}
      {p.open_url && (
        <Button onClick={open} title={p.open_url}>
          <ExternalLink size={12} className="mr-1 inline align-[-1px]" />
          Open Original
        </Button>
      )}
    </div>
  );
}

/* --- Papers ----------------------------------------------------------------- */

export function useWorks() {
  return useQuery({ queryKey: ["works"], queryFn: () => get<WorkCount[]>("/works") });
}

export function PapersView({ show }: { show: (id: string) => void }) {
  const works = useWorks();
  if (works.isSuccess && !works.data.length)
    return (
      <Empty title="No papers yet">
        Items show up here once Cerebri knows the paper they come from: pages with a DOI, captures of them, and Zotero annotations.
      </Empty>
    );
  return (
    <div className="mx-auto max-w-180 p-3.5">
      <h1 className="mb-3 text-title font-semibold">Papers</h1>
      <div className="divide-y divide-line">
        {works.data?.map((w) => (
          <button
            type="button"
            key={w.work.id}
            onClick={() => show(w.work.id)}
            className="flex w-full items-baseline gap-3 rounded-md px-2 py-2 text-left hover:bg-hover"
          >
            <span className="min-w-0 flex-1">
              <span className="block truncate font-medium">{w.work.title ?? w.work.doi ?? w.work.arxiv ?? "Untitled paper"}</span>
              <span className="block truncate text-note text-quiet">{workLine(w.work) || w.work.doi}</span>
            </span>
            <span className="text-note text-quiet">{w.items}</span>
          </button>
        ))}
      </div>
    </div>
  );
}

export function PaperView({ id, open }: { id: string; open: (id: string) => void }) {
  const notice = useNotice();
  const works = useWorks();
  const query = useItems({ work: id });
  const own = works.data?.find((w) => w.work.id === id);
  if (works.isSuccess && !own) return <Empty title="Nothing from this paper">Its items may be in the trash.</Empty>;
  if (!own) return null;
  const copy = () =>
    navigator.clipboard.writeText(JSON.stringify([own.csl], null, 2)).then(
      () => notice({ text: "CSL JSON copied, for Zotero, Pandoc and other reference tools" }),
      (e: Error) => notice({ text: e.message, bad: true }),
    );
  return (
    <div className="p-3.5">
      <header className="mb-3 flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <h1 className="text-title font-semibold">{own.work.title ?? "Untitled paper"}</h1>
          <p className="text-note text-quiet">
            {[own.work.authors.join("; "), own.work.year, own.work.doi && `doi:${own.work.doi}`].filter(Boolean).join(" · ")}
          </p>
        </div>
        <IconButton label="Copy as CSL JSON" onClick={copy}>
          <Copy size={14} />
        </IconButton>
      </header>
      <Masonry cards={query.cards} open={open} />
      <More query={query} />
    </div>
  );
}

const told = (r: ZoteroSync) =>
  [`${r.added} new`, r.known && `${r.known} here already`, r.skipped && `${r.skipped} drawings and areas left out`]
    .filter(Boolean)
    .join(", ");

/* --- Settings ------------------------------------------------------------- */

export function ZoteroSection() {
  const client = useQueryClient();
  const notice = useNotice();
  const state = useQuery({ queryKey: ["zotero"], queryFn: () => get<ZoteroSettings>("/zotero") });
  const changed = () => client.invalidateQueries({ queryKey: ["zotero"] });
  const bad = (e: Error) => {
    notice({ text: e.message, bad: true });
    changed();
  };
  const turn = useMutation({ mutationFn: (on: boolean) => call("PUT", "/zotero", { on }), onSuccess: changed, onError: bad });
  const sync = useMutation({
    mutationFn: () => call<ZoteroSync>("POST", "/zotero/sync"),
    onSuccess: (r) => {
      notice({ text: `Zotero: ${told(r)}.` });
      changed();
      client.invalidateQueries({ queryKey: ["items"] });
    },
    onError: bad,
  });
  const s = state.data;
  const last = s?.last_sync && `Last synced ${dayName(localDay(new Date(s.last_sync)))}`;
  return (
    <Group
      title="Zotero"
      note="Highlights and notes made in Zotero come in with their paper and page. Zotero must be open, with “Allow other applications on this computer to communicate with Zotero” on in its Advanced settings."
    >
      <Setting name="Bring in annotations" detail="Every ten minutes while this is on. Nothing is changed in Zotero.">
        <Switch label="Bring in annotations" on={!!s?.on} disabled={!s} set={(on) => turn.mutate(on)} />
      </Setting>
      <Setting name="Sync now" detail={s?.last_error ?? (s?.last_result ? `${last}: ${told(s.last_result)}` : last)}>
        <Button disabled={sync.isPending} onClick={() => sync.mutate()}>
          {sync.isPending ? "Syncing…" : "Sync Now"}
        </Button>
      </Setting>
    </Group>
  );
}
