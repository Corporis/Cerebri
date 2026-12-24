// The service's own interface routes. Cookies sign the browser in.

export type Kind = "image" | "link" | "text" | "pdf" | "file";
export type Place = "title" | "note" | "tags" | "body" | "text_in_image" | "caption" | "url" | "file_name" | "source" | "color";
export type State = "waiting" | "running" | "done" | "failed" | "skipped" | "cancelled";

export interface Stage {
  stage: "thumbnail" | "text" | "properties" | "hash" | "page" | "snapshot" | "understanding";
  state: State;
  attempts: number;
  error: string | null;
}

export interface Card {
  id: string;
  kind: Kind;
  title: string;
  own_title: string | null;
  excerpt: string | null;
  captured_at: string;
  saved_at: string;
  client: string;
  site: string | null;
  url: string | null;
  tags: string[];
  folder: string | null;
  daily: boolean;
  width: number | null;
  height: number | null;
  has_thumbnail: boolean;
  trashed: boolean;
  caption: string | null;
  title_by_ai: boolean;
  kept_out: boolean;
  archived: boolean;
  pages: number | null;
  reason?: string;
  matched_in?: Place[];
  snippet?: string | null;
  stages?: Stage[];
  identical?: boolean;
}

export interface Line {
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Item extends Card {
  note: string | null;
  text: string | null;
  lines: Line[];
  colors: { hex: string; share: number }[];
  alike: Card[];
  stages: Stage[];
  bytes: number | null;
  media_type: string | null;
  file_name: string | null;
  application: string | null;
  window_title: string | null;
  device: string | null;
  related: Card[];
  /** Width and height of each page of a PDF. */
  sheets: [number, number][];
  snapshot_at: string | null;
  highlights: Highlight[];
  collections: Collection[];
  private: boolean;
  ai: Described | null;
  source: Source | null;
}

export type Ink = "yellow" | "green" | "blue" | "pink";

export interface Highlight {
  id: string;
  color: Ink;
  quote: string;
  before: string;
  after: string;
  start: number;
  page: number | null;
  note: string | null;
  created_at: string;
}

export interface Collection {
  id: string;
  name: string;
  query: string | null;
  count: number | null;
}

export interface Described {
  provider: string;
  created_at: string;
  suggestions: { title: string | null; tags: string[] };
  result: {
    model: string | null;
    caption: string | null;
    summary: string | null;
    content_type: string | null;
    key_points: { text: string; from: "image" | "text" }[];
  };
}

export interface AgentSettings {
  provider: string | null;
  model: string | null;
  address: string | null;
  monthly_limit: number | null;
  paused: boolean;
  only_chosen: boolean;
  images_since_ms: number | null;
}

export interface Agents {
  settings: AgentSettings;
  usage: { calls: number; tokens_in: number; tokens_out: number };
  providers: { id: string; ready: boolean; why_not: string | null; has_key: boolean }[];
  private_folders: string[];
}

export interface Approval {
  id: string;
  who: string;
  reason: string;
  expires_at: string;
  item: Card;
}

export interface Overview {
  items: number;
  captures_today: number;
  in_progress: number;
  for_agents: number;
  approvals: number;
  needs_attention: number;
  trashed: number;
  bytes: number;
  root: string;
  version: string;
}

export interface Token {
  id: string;
  name: string;
  scopes: string[];
  created_at: string;
  last_used_at: string | null;
}

export class Refused extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly item?: string,
  ) {
    super(message);
  }
}

/** What to tell about anything thrown. Only a `Refused` was written for people. */
export function problemOf(e: unknown): string {
  if (e instanceof Refused) return e.message;
  console.error(e);
  return `This window ran into a mistake of its own. Close it, open it again and try once more. (${e instanceof Error ? e.message : String(e)})`;
}

async function ask(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(`/app${path}`, {
      method,
      signal,
      ...(body instanceof FormData || typeof body === "string"
        ? { body }
        : body !== undefined && {
            body: JSON.stringify(body),
            headers: { "content-type": "application/json" },
          }),
    });
  } catch {
    throw new Refused("offline", "Cerebri does not answer. Quit and open it again.");
  }
  if (!response.ok) {
    const answer = await response.json().catch(() => null);
    throw new Refused(answer?.error?.code ?? "unknown", answer?.error?.message ?? `Cerebri answered with error ${response.status} and no reason. Quit and open it again.`, answer?.error?.item_id);
  }
  return response;
}

export async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await ask(method, path, body);
  return response.status === 204 ? (undefined as T) : response.json();
}

/** Reads an answer that comes line by line, each a JSON object. */
export async function callLines<T>(path: string, body: unknown, signal: AbortSignal, each: (line: T) => void) {
  const response = await ask("POST", path, body, signal);
  if (!response.body) return;
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let rest = "";
  for (;;) {
    const { done, value } = await reader.read().catch(() => {
      throw new Refused("offline", "The connection to Cerebri was lost before it finished. Quit and open it again if this happens twice.");
    });
    if (done) return;
    const lines = (rest + value).split("\n");
    rest = lines.pop() ?? "";
    for (const line of lines) if (line) each(JSON.parse(line) as T);
  }
}

export const get = <T>(path: string) => call<T>("GET", path);

export const originalUrl = (id: string) => `/app/items/${id}/original`;
/** Like the original, in a form every browser shows. */
export const viewUrl = (id: string) => `/app/items/${id}/view`;
export const thumbnailUrl = (id: string) => `/app/items/${id}/thumbnail`;

const two = (n: number) => String(Math.trunc(Math.abs(n))).padStart(2, "0");

export function localDay(at = new Date()): string {
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}

/** With the offset of this place, which decides the day folder. */
function localTime(at = new Date()): string {
  const east = -at.getTimezoneOffset();
  const offset = `${east < 0 ? "-" : "+"}${two(east / 60)}:${two(east % 60)}`;
  return `${localDay(at)}T${two(at.getHours())}:${two(at.getMinutes())}:${two(at.getSeconds())}${offset}`;
}

export type Adding = { file: File } | { url: string } | { text: string };

const IMAGES = /\.(png|jpe?g|webp|gif|tiff?|hei[cf])$/i;

/** What to call a file. A page saved by SingleFile says where it came from. */
async function kindOf(file: File): Promise<{ kind: Kind; url?: string }> {
  if (IMAGES.test(file.name) || /^image\/(png|jpeg|webp|gif|tiff|heic|heif)$/.test(file.type)) return { kind: "image" };
  if (/\.pdf$/i.test(file.name) || file.type === "application/pdf") return { kind: "pdf" };
  if (/\.html?$/i.test(file.name)) {
    const head = await file.slice(0, 4000).text();
    const url = /Page saved with SingleFile\s+url:\s*(https?:\/\/\S+)/.exec(head)?.[1];
    if (url) return { kind: "link", url };
  }
  return { kind: "file" };
}

/** `again`: also if the address is there already. */
/** Where a pasted thing came from, as the service reads it off the pasteboard. */
export type PastedFrom = Record<string, unknown> & { captured_at?: string; url?: string };

export async function pastedFrom(): Promise<PastedFrom | null> {
  try {
    return (await get<{ source: PastedFrom | null }>("/pasteboard-source")).source;
  } catch {
    return null;
  }
}

export async function add(what: Adding, again = false, from: PastedFrom | null = null): Promise<Card> {
  const form = new FormData();
  const given = "file" in what ? await kindOf(what.file) : null;
  const kind = given?.kind ?? ("url" in what ? "link" : "text");
  // A link's address is the one pasted; where it was copied is not it.
  const { url: fromUrl, captured_at, observed_by, ...rest } = from ?? {};
  const seen = (observed_by ?? {}) as Record<string, unknown>;
  if (kind === "link") delete seen.url;
  const item = {
    schema_version: 1,
    kind,
    source: {
      ...rest,
      client: "cerebri",
      captured_at: captured_at ?? localTime(),
      intent: "explicit",
      url: "url" in what ? what.url : (given?.url ?? fromUrl ?? null),
      ...(Object.keys(seen).length ? { observed_by: seen } : {}),
    },
    text: "text" in what ? what.text : null,
    idempotency_key: crypto.randomUUID(),
  };
  form.append("item", JSON.stringify(item));
  if ("file" in what) form.append("file", what.file);
  return call("POST", `/items?again=${again || !!given?.url}`, form);
}

/** One address on its own is a link; everything else is text. */
export function fromText(text: string): Adding | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  return /^https?:\/\/\S+$/i.test(trimmed) ? { url: trimmed } : { text };
}

export type ZoteroSync = { added: number; known: number; skipped: number };

export type ZoteroSettings = {
  on: boolean;
  last_sync: string | null;
  last_result: ZoteroSync | null;
  last_error: string | null;
};

/** Where an item came from, as the client saw it. Its words come from elsewhere. */
export interface Source {
  url: string | null;
  document: string | null;
  /** Counted from 0. */
  page: number | null;
  anchor: { exact: string; prefix: string | null; suffix: string | null } | null;
  open_url: string | null;
}
