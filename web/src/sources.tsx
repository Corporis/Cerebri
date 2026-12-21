import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";

import { call, get, localDay, type Source, type ZoteroSettings, type ZoteroSync } from "./api";
import { Button, dayName, Group, Setting, Switch, useNotice } from "./parts";

/** A page's host, or a file's name. */
function place(source: Source): string | null {
  if (source.document) {
    const name = source.document.split("/").pop() ?? source.document;
    try {
      return decodeURIComponent(name);
    } catch {
      return name;
    }
  }
  if (!source.url) return null;
  try {
    return new URL(source.url).host.replace(/^www\./, "");
  } catch {
    return source.url;
  }
}

/** The Source part of an item: where it came from, and the way back. */
export function SourceFacts({ id, source }: { id: string; source: Source }) {
  const notice = useNotice();
  const open = () => call("POST", `/items/${id}/open-source`).catch((e: Error) => notice({ text: e.message, bad: true }));
  const where = place(source);
  return (
    <div className="mb-1.5 space-y-1">
      {where && (
        <p className="break-all" title={source.document ?? source.url ?? undefined}>
          {[where, source.page != null && `page ${source.page + 1}`].filter(Boolean).join(" · ")}
        </p>
      )}
      {source.open_url && (
        <Button onClick={open} title={source.open_url}>
          <ExternalLink size={12} className="mr-1 inline align-[-1px]" />
          Open Original
        </Button>
      )}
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
