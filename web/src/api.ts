// The service's own interface routes. Cookies sign the browser in.

export type Kind = "image" | "link" | "text";
export type Place = "title" | "note" | "tags" | "body" | "text_in_image" | "caption" | "url" | "file_name" | "color";
export type State = "waiting" | "running" | "done" | "failed" | "skipped" | "cancelled";

export interface Stage {
  stage: "thumbnail" | "text" | "properties" | "hash" | "page" | "understanding";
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
  private: boolean;
  ai: Described | null;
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
  every_capture: boolean;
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
  ) {
    super(message);
  }
}

export async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`/app${path}`, {
      method,
      ...(body instanceof FormData
        ? { body }
        : body !== undefined && {
            body: JSON.stringify(body),
            headers: { "content-type": "application/json" },
          }),
    });
  } catch {
    throw new Refused("offline", "Cerebri is not running.");
  }
  if (!response.ok) {
    const answer = await response.json().catch(() => null);
    throw new Refused(answer?.error?.code ?? "unknown", answer?.error?.message ?? "Something went wrong.");
  }
  return response.status === 204 ? (undefined as T) : response.json();
}

export const get = <T>(path: string) => call<T>("GET", path);

export const originalUrl = (id: string) => `/app/items/${id}/original`;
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

export function add(what: Adding): Promise<Card> {
  const form = new FormData();
  const item = {
    schema_version: 1,
    kind: "file" in what ? "image" : "url" in what ? "link" : "text",
    source: {
      client: "cerebri",
      captured_at: localTime(),
      intent: "explicit",
      url: "url" in what ? what.url : null,
    },
    text: "text" in what ? what.text : null,
    idempotency_key: crypto.randomUUID(),
  };
  form.append("item", JSON.stringify(item));
  if ("file" in what) form.append("file", what.file);
  return call("POST", "/items", form);
}

/** One address on its own is a link; everything else is text. */
export function fromText(text: string): Adding | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  return /^https?:\/\/\S+$/i.test(trimmed) ? { url: trimmed } : { text };
}
