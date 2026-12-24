import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Archive,
  ArchiveRestore,
  ChevronLeft,
  Copy,
  Download,
  ExternalLink,
  EyeOff,
  RotateCw,
  ScanText,
  Trash2,
  X,
} from "lucide-react";
import { useState } from "react";

import { type Card, call, get, type Highlight, type Item, originalUrl, thumbnailUrl, viewUrl } from "./api";
import { Button, clock, cx, dayName, Editable, Empty, IconButton, origin, size, useNotice } from "./parts";
import { Described, DescribeButton } from "./agents";
import { InCollections, Ink } from "./organize";
import { type Chosen, INKS, PdfReader, place, Sheet, TextReader } from "./reader";
import { SourceFacts } from "./sources";
import { CancelStep, Reveal, Small, Step, useRetry } from "./views";

/** Up to the size the image really has. */
function Picture({ item, boxes }: { item: Item; boxes: boolean }) {
  const { width, height } = item;
  if (!width || !height) return <img src={viewUrl(item.id)} alt={item.title} className="max-h-full max-w-full object-contain" />;
  return (
    <Sheet
      href={viewUrl(item.id)}
      label={item.title}
      width={width}
      height={height}
      lines={item.lines}
      boxes={boxes}
      className="max-h-full max-w-full"
    />
  );
}

export function Part({ title, action, children }: { title: string; action?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="mb-4">
      <header className="mb-1 flex h-6 items-center justify-between text-note text-quiet">
        <h2>{title}</h2>
        {action}
      </header>
      {children}
    </section>
  );
}

function Other({ card, note, open }: { card: Card; note?: string; open: (id: string) => void }) {
  return (
    <button
      type="button"
      onClick={() => open(card.id)}
      className="flex w-full items-center gap-2 rounded-sm p-1 text-left hover:bg-hover"
    >
      <Small card={card} />
      <span className="min-w-0">
        <span className="block truncate text-note">{card.title}</span>
        <span className="line-clamp-2 text-small text-quiet">
          {note && `${note} · `}
          {dayName(card.captured_at.slice(0, 10))}
        </span>
      </span>
    </button>
  );
}

function Mark(props: { mark: Highlight; lost: boolean; active: boolean; choose: () => void; changed: () => void }) {
  const { mark } = props;
  const notice = useNotice();
  const act = (method: string, change?: unknown) =>
    call(method, `/highlights/${mark.id}`, change).then(props.changed, (e: Error) => notice({ text: e.message, bad: true }));
  return (
    <div className={cx("group mb-1 rounded-md p-1.5", props.active ? "bg-accent-soft" : "hover:bg-hover")}>
      <button type="button" onClick={props.choose} className="flex w-full gap-2 text-left">
        <Ink color={mark.color} />
        <span className="line-clamp-3 min-w-0 flex-1 text-note break-words">{mark.quote}</span>
      </button>
      {props.lost && <p className="ml-4.5 text-small text-quiet">Not in the current text</p>}
      <div className="ml-4.5">
        <Editable label="Note on this highlight" placeholder="Add a note" value={mark.note ?? ""} save={(note) => act("PATCH", { note })} className="text-note placeholder:text-quiet" />
      </div>
      {props.active && (
        <div className="ml-3.5 flex items-center gap-0.5">
          {INKS.map((color) => (
            <IconButton key={color} label={`Make it ${color}`} on={color === mark.color} onClick={() => act("PATCH", { color })}>
              <span className="size-3 rounded-full" style={{ background: `var(--ink-${color})` }} />
            </IconButton>
          ))}
          <span className="flex-1" />
          <IconButton label="Remove the highlight" onClick={() => act("DELETE")}>
            <Trash2 size={13} />
          </IconButton>
        </div>
      )}
    </div>
  );
}

export function Detail(props: {
  mark?: string;
  id: string;
  close: () => void;
  open: (id: string) => void;
  findColor: (hex: string) => void;
}) {
  const { id, close } = props;
  const client = useQueryClient();
  const notice = useNotice();
  const [boxes, setBoxes] = useState(false);
  const [tag, setTag] = useState("");
  const [saved, setSaved] = useState(false);
  const [active, setActive] = useState<string | null>(props.mark ?? null);
  const query = useQuery({
    queryKey: ["item", id],
    queryFn: () => get<Item>(`/items/${id}`),
    refetchInterval: (q) =>
      q.state.data?.stages.some((s) => s.state === "waiting" || s.state === "running") ? 1000 : false,
  });
  const bad = (e: Error) => notice({ text: e.message, bad: true });
  const edit = useMutation({
    mutationFn: (change: { title?: string; note?: string; tags?: string[]; private?: boolean; archived?: boolean }) => call("PATCH", `/items/${id}`, change),
    onSettled: () => client.invalidateQueries(),
    onError: bad,
  });
  const remove = useMutation({
    mutationFn: () => call("DELETE", `/items/${id}`),
    onSuccess: () => {
      close();
      client.invalidateQueries();
      notice({
        text: "Moved to the Trash",
        action: {
          label: "Undo",
          run: () => call("POST", `/items/${id}/restore`).then(() => client.invalidateQueries(), bad),
        },
      });
    },
    onError: bad,
  });
  const retry = useRetry();
  if (query.isError)
    return (
      <Empty title="This item cannot be shown">
        {query.error.message} <button type="button" className="text-accent" onClick={close}>Go back</button>
      </Empty>
    );
  const item = query.data;
  if (!item) return null;
  const imageText = item.lines.map((l) => l.text).join("\n");
  const copy = (text: string) => navigator.clipboard.writeText(text).then(() => notice({ text: "Text copied" }), bad);
  const marking = {
    marks: item.highlights,
    active,
    choose: setActive,
    save: (chosen: Chosen, color: string) =>
      void call<Highlight>("POST", `/items/${id}/highlights`, { ...chosen, color }).then((made) => {
        setActive(made.id);
        client.invalidateQueries();
      }, bad),
  };
  const lost = (m: Highlight) => item.kind !== "pdf" && !place(item.text ?? "", m);
  const addTag = () => {
    if (tag.trim()) edit.mutate({ tags: [...item.tags, tag] });
    setTag("");
  };
  return (
    <div className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-1 border-b border-line px-2">
        <IconButton label="Back" onClick={close}>
          <ChevronLeft size={16} />
        </IconButton>
        <span className="flex-1" />
        {item.snapshot_at && (
          <div role="group" aria-label="View" className="mr-2 flex rounded-md bg-field p-0.5 text-note">
            {[false, true].map((whole) => (
              <button
                key={String(whole)}
                type="button"
                aria-pressed={saved === whole}
                onClick={() => setSaved(whole)}
                className={cx("h-5 rounded-sm px-2", saved === whole && "bg-accent-soft text-accent")}
              >
                {whole ? "Saved Page" : "Reader"}
              </button>
            ))}
          </div>
        )}
        {item.kind === "image" && (
          <IconButton label="Show where text was found" on={boxes} disabled={!imageText} onClick={() => setBoxes(!boxes)}>
            <ScanText size={15} />
          </IconButton>
        )}
        {item.file_name && (
            <a
              href={originalUrl(id)}
              download={item.file_name ?? true}
              title="Download the original"
              aria-label="Download the original"
              className="grid size-6 place-items-center rounded-sm hover:bg-hover"
            >
              <Download size={15} />
            </a>
        )}
        {item.url && (
          <a
            href={item.url}
            target="_blank"
            rel="noreferrer noopener"
            title="Open the page"
            aria-label="Open the page"
            className="grid size-6 place-items-center rounded-sm hover:bg-hover"
          >
            <ExternalLink size={15} />
          </a>
        )}
        <IconButton
          label={
            item.kept_out
              ? item.private
                ? "Kept from agents. Click to share"
                : "Its folder is kept from agents"
              : "Keep from agents"
          }
          on={item.kept_out}
          disabled={item.kept_out && !item.private}
          onClick={() => edit.mutate({ private: !item.private })}
        >
          <EyeOff size={15} />
        </IconButton>
        <DescribeButton item={item} />
        <IconButton
          label={item.archived ? "Put back into the library" : "Archive"}
          on={item.archived}
          onClick={() => edit.mutate({ archived: !item.archived })}
        >
          {item.archived ? <ArchiveRestore size={15} /> : <Archive size={15} />}
        </IconButton>
        <IconButton label="Move to the Trash" onClick={() => remove.mutate()}>
          <Trash2 size={15} />
        </IconButton>
      </div>
      <div className="flex min-h-0 flex-1">
        {item.kind === "image" ? (
          <div className="grid min-w-0 flex-1 place-items-center overflow-auto p-8">
            <Picture item={item} boxes={boxes} />
          </div>
        ) : saved ? (
          <iframe
            title={`${item.title}, as it was saved`}
            src={`/app/items/${id}/snapshot`}
            sandbox="allow-popups allow-popups-to-escape-sandbox"
            className="min-w-0 flex-1 bg-white"
          />
        ) : item.sheets.length ? (
          <PdfReader item={item} {...marking} />
        ) : (
          <article className="min-w-0 flex-1 overflow-y-auto px-8 pt-10 pb-24">
            <div className="mx-auto max-w-[66ch]">
              {item.kind !== "text" && item.text && <h1 className="mb-4 text-[26px] leading-8 font-semibold text-balance">{item.title}</h1>}
              {item.kind === "link" && item.has_thumbnail && (
                <img src={thumbnailUrl(id)} alt="" className="mb-6 max-h-80 w-full rounded-lg object-cover" />
              )}
              <TextReader text={item.text ?? ""} {...marking} />
              {(item.kind === "pdf" || item.kind === "file") && !item.text && (
                <Empty title={item.file_name ?? item.title}>
                  Cerebri keeps this file but cannot show it. Download it, or show it in Finder.
                </Empty>
              )}
              {item.kind === "link" && !item.text && (
                <p className="text-quiet">The address is saved. Its text has not been read.</p>
              )}
            </div>
          </article>
        )}
        <aside aria-label="Details" className="w-70 shrink-0 overflow-y-auto border-l border-line bg-side p-3.5">
          <Editable
            label="Title"
            placeholder={item.title}
            value={item.own_title ?? ""}
            save={(title) => edit.mutate({ title })}
            className="text-title font-semibold placeholder:text-ink"
          />
          <p className="mb-4 text-note text-quiet">
            {origin(item)}, {clock(item.captured_at)}
          </p>

          <Described item={item} />

          <Part title="My notes">
            <Editable
              label="Note"
              placeholder="Add a note"
              value={item.note ?? ""}
              lines={2}
              save={(note) => edit.mutate({ note })}
            />
          </Part>

          {!!item.highlights.length && (
            <Part title="Highlights">
              {item.highlights.map((m) => (
                <Mark
                  key={m.id}
                  mark={m}
                  lost={lost(m)}
                  active={active === m.id}
                  choose={() => {
                    setSaved(false);
                    setActive(m.id);
                  }}
                  changed={() => void client.invalidateQueries()}
                />
              ))}
            </Part>
          )}

          <Part title="Collections">
            <InCollections id={id} own={item.collections} />
          </Part>

          <Part title="My tags">
            <div className="flex flex-wrap gap-1.5">
              {item.tags.map((t) => (
                <span key={t} className="flex h-6 items-center gap-1 rounded-md bg-field pr-1 pl-2 text-note">
                  {t}
                  <button
                    type="button"
                    aria-label={`Remove the tag ${t}`}
                    className="rounded-sm text-quiet hover:text-ink"
                    onClick={() => edit.mutate({ tags: item.tags.filter((x) => x !== t) })}
                  >
                    <X size={12} />
                  </button>
                </span>
              ))}
              <input
                aria-label="Add a tag"
                placeholder="Add a tag"
                value={tag}
                maxLength={100}
                onChange={(e) => setTag(e.target.value)}
                onBlur={addTag}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing) addTag();
                }}
                className="h-6 w-24 rounded-md px-1.5 text-note placeholder:text-quiet hover:bg-hover"
              />
            </div>
          </Part>

          {imageText && (
            <Part
              title="Text in image"
              action={
                <IconButton label="Copy all text" onClick={() => copy(imageText)}>
                  <Copy size={13} />
                </IconButton>
              }
            >
              <p className="max-h-60 overflow-y-auto rounded-md bg-field p-2.5 text-note whitespace-pre-wrap break-words select-text">
                {imageText}
              </p>
            </Part>
          )}

          {!!item.colors.length && (
            <Part title="Colors">
              <div className="flex gap-1.5">
                {item.colors.map((c) => (
                  <button
                    key={c.hex}
                    type="button"
                    title={`Find images with ${c.hex}`}
                    aria-label={`Find images with the color ${c.hex}`}
                    onClick={() => props.findColor(c.hex)}
                    className="size-6 rounded-md border border-line"
                    style={{ background: c.hex }}
                  />
                ))}
              </div>
            </Part>
          )}

          {!!item.alike.length && (
            <Part title="Looks the same">
              {item.alike.map((c) => (
                <Other key={c.id} card={c} open={props.open} note={c.identical ? "Identical" : "Very similar"} />
              ))}
            </Part>
          )}

          {!!item.related.length && (
            <Part title="Related">
              {item.related.map((c) => (
                <Other key={c.id} card={c} open={props.open} note={c.reason} />
              ))}
            </Part>
          )}

          {item.stages.some((s) => s.state !== "done") && (
            <Part
              title="Processing"
              action={
                item.stages.some((s) => s.state === "failed" || s.error) && (
                  <IconButton label="Try again" onClick={() => retry.mutate(item)}>
                    <RotateCw size={13} />
                  </IconButton>
                )
              }
            >
              <div className="space-y-1">
                {item.stages
                  .filter((s) => s.state !== "done")
                  .map((s) => (
                    <div key={s.stage}>
                      <span className="flex items-center gap-1">
                        <Step stage={s} />
                        <CancelStep id={id} stage={s} />
                      </span>
                      {s.error && <p className="ml-4.5 text-small text-quiet">{s.error}</p>}
                    </div>
                  ))}
              </div>
            </Part>
          )}

          {(item.source || item.url || item.folder || item.application || item.window_title) && (
          <Part
            title="Source"
            action={item.file_name && <Reveal id={id} label="Show the file in Finder" />}
          >
            <div className="space-y-0.5 text-note break-words">
              {item.source ? (
                <SourceFacts id={id} source={item.source} />
              ) : (
                item.url && <p className="line-clamp-3 break-all">{item.url}</p>
              )}
              {item.application && <p>{item.application}</p>}
              {item.window_title && <p>{item.window_title}</p>}
              {item.folder && <p>{item.folder}</p>}
              {item.bytes != null && (
                <p className={cx("text-quiet")}>
                  {item.media_type?.replace(/^.*\//, "").replace("octet-stream", "file").toUpperCase()}
                  {item.width && ` · ${item.width} × ${item.height}`} · {size(item.bytes)}
                </p>
              )}
            </div>
          </Part>
          )}
          {item.trashed && <Button onClick={close}>Back</Button>}
        </aside>
      </div>
    </div>
  );
}
