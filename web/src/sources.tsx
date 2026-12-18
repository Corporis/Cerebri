import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { call, get, localDay, type ZoteroSettings, type ZoteroSync } from "./api";
import { Button, dayName, Group, Setting, Switch, useNotice } from "./parts";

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
