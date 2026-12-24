import {
  type ButtonHTMLAttributes,
  createContext,
  Fragment,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";

import type { Card, Overview, Place } from "./api";

export const cx = (...parts: (string | false | null | undefined)[]) => parts.filter(Boolean).join(" ");

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement>;

/** An icon without words; the name shows on hover and is read aloud. */
export function IconButton({ label, on, className, ...rest }: ButtonProps & { label: string; on?: boolean }) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      aria-pressed={on}
      className={cx(
        "grid size-6 shrink-0 place-items-center rounded-sm hover:bg-hover disabled:opacity-40",
        on ? "bg-accent-soft text-accent" : "text-ink",
        className,
      )}
      {...rest}
    />
  );
}

export function Button({ primary, className, ...rest }: ButtonProps & { primary?: boolean }) {
  return (
    <button
      type="button"
      className={cx(
        "h-6 shrink-0 rounded-md px-2.5 disabled:opacity-40",
        primary ? "bg-accent-fill text-white hover:brightness-95" : "bg-field hover:brightness-95",
        className,
      )}
      {...rest}
    />
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="grid h-full place-content-center gap-1 p-8 text-center">
      <p className="text-title font-medium">{title}</p>
      <p className="max-w-80 text-balance text-quiet">{children}</p>
    </div>
  );
}

export const PLACES: Record<Place, string> = {
  title: "Title",
  note: "Note or highlight",
  tags: "Tags",
  body: "Text",
  text_in_image: "Text in image",
  caption: "Described by AI",
  url: "Address",
  file_name: "File name",
  source: "Saved from",
  color: "Color",
};

/** The plain words of a query, without filters and signs. */
function wordsOf(query: string): string[] {
  return query
    .replace(/(^|[\s(])-?(kind|tag|from|to|color|type|app):("[^"]*"?|[^\s)]*)/gi, " ")
    .split(/[\s()"|]+/)
    .filter((w) => w && !["OR", "AND", "NOT"].includes(w) && !w.startsWith("-"));
}

/** Marks the words of a query in a text, without reading the text as HTML. */
export function Marked({ text, query }: { text: string; query: string }) {
  const words = wordsOf(query).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!words.length) return text;
  return text.split(new RegExp(`(${words.join("|")})`, "gi")).map((part, i) =>
    i % 2 ? (
      <mark key={i} className="bg-transparent font-medium text-accent">
        {part}
      </mark>
    ) : (
      <Fragment key={i}>{part}</Fragment>
    ),
  );
}

export function Switch(props: { label: string; on: boolean; disabled?: boolean; set: (on: boolean) => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={props.label}
      aria-checked={props.on}
      disabled={props.disabled}
      onClick={() => props.set(!props.on)}
      className={cx(
        "h-4.5 w-8 shrink-0 rounded-full p-0.5 disabled:opacity-40",
        props.on ? "bg-accent-fill" : "bg-field inset-ring inset-ring-line",
      )}
    >
      <span className={cx("block size-3.5 rounded-full bg-white shadow-sm transition-transform", props.on && "translate-x-3.5")} />
    </button>
  );
}

export function Group({ title, note, children }: { title: string; note?: ReactNode; children: ReactNode }) {
  return (
    <section className="mb-5">
      <h2 className="mb-1.5 px-1 text-note text-quiet">{title}</h2>
      <div className="divide-y divide-line rounded-lg border border-line bg-card px-3.5">{children}</div>
      {note && <p className="mt-1.5 px-1 text-note text-quiet">{note}</p>}
    </section>
  );
}

export function Setting({ name, detail, children }: { name: string; detail?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex min-h-11 items-center gap-3 py-2">
      <div className="min-w-0 flex-1">
        <p>{name}</p>
        {detail && <p className="text-note text-quiet">{detail}</p>}
      </div>
      {children}
    </div>
  );
}

export function size(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let n = bytes;
  let unit = 0;
  while (n >= 1000 && unit < 4) {
    n /= 1000;
    unit += 1;
  }
  return `${n >= 10 || unit === 0 ? Math.round(n) : n.toFixed(1)} ${units[unit]}`;
}

/** A day as it was where the capture was taken, so never shifted. */
export function dayName(day: string, style: "short" | "long" = "short"): string {
  const at = new Date(`${day}T12:00:00`);
  const sameYear = at.getFullYear() === new Date().getFullYear();
  return at.toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    ...(style === "long" && { weekday: "short" }),
    ...(!sameYear && { year: "numeric" }),
  });
}

export const clock = (time: string) => time.slice(11, 16);

export function origin(card: Card): string {
  const when = dayName(card.captured_at.slice(0, 10));
  if (card.kind === "link") return `${card.site ?? "Link"} · ${when}`;
  if (card.kind === "text") return `Note · ${when}`;
  if (card.kind === "pdf") return `PDF${card.pages ? `, ${card.pages} ${card.pages === 1 ? "page" : "pages"}` : ""} · ${when}`;
  if (card.kind === "file") return `File · ${when}`;
  const client = card.client.charAt(0).toUpperCase() + card.client.slice(1);
  return card.daily ? `${client} capture · ${when}` : `Image · ${when}`;
}

interface Action {
  label: string;
  run: () => void;
}

interface Notice {
  text: string;
  bad?: boolean;
  action?: Action;
  second?: Action;
}

const Notices = createContext<(notice: Notice) => void>(() => {});
export const useNotice = () => useContext(Notices);

export function NoticeHost({ children }: { children: ReactNode }) {
  const [notice, setNotice] = useState<Notice | null>(null);
  const show = useCallback((next: Notice) => setNotice(next), []);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(null), notice.action || notice.bad ? 8000 : 3000);
    return () => clearTimeout(timer);
  }, [notice]);
  return (
    <Notices value={show}>
      {children}
      <div role="status" className="pointer-events-none fixed inset-x-0 bottom-22 z-50 grid place-items-center">
        {notice && (
          <div className="pointer-events-auto flex max-w-[80vw] items-center gap-3 rounded-lg border border-line bg-card px-3 py-2 shadow-lg">
            <span className={cx(notice.bad && "text-bad")}>{notice.text}</span>
            {[notice.action, notice.second].map(
              (action) =>
                action && (
                  <button
                    key={action.label}
                    type="button"
                    className="shrink-0 font-medium text-accent"
                    onClick={() => {
                      action.run();
                      setNotice(null);
                    }}
                  >
                    {action.label}
                  </button>
                ),
            )}
          </div>
        )}
      </div>
    </Notices>
  );
}

/** A text that saves when it loses focus, and on Return if it is one line. */
export function Editable(props: {
  value: string;
  label: string;
  placeholder: string;
  lines?: number;
  className?: string;
  save: (text: string) => void;
}) {
  const [text, setText] = useState(props.value);
  const focused = useRef(false);
  useEffect(() => {
    if (!focused.current) setText(props.value);
  }, [props.value]);
  return (
    <textarea
      aria-label={props.label}
      placeholder={props.placeholder}
      rows={props.lines ?? 1}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onFocus={() => {
        focused.current = true;
      }}
      onBlur={() => {
        focused.current = false;
        if (text.trim() !== props.value.trim()) props.save(text);
      }}
      onKeyDown={(e) => {
        // Return also confirms a Chinese word being typed; that one is not for us.
        if (e.key === "Enter" && !props.lines && !e.nativeEvent.isComposing) {
          e.preventDefault();
          e.currentTarget.blur();
        }
      }}
      className={cx(
        "field-sizing-content -mx-1.5 w-[calc(100%+12px)] resize-none rounded-sm px-1.5 py-0.5 hover:bg-hover focus:bg-card",
        props.className ?? "placeholder:text-quiet",
      )}
    />
  );
}

export const busy = (o?: Overview) => (o?.in_progress ?? 0) > 0;
