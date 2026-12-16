import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy, LoaderCircle, Sparkles, WandSparkles, X } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import {
  type Agents,
  type AgentSettings,
  type Approval,
  call,
  get,
  type Item,
  localDay,
  thumbnailUrl,
} from "./api";
import { Button, cx, dayName, Group, IconButton, Setting, Switch, useNotice } from "./parts";

const useAgents = () => useQuery({ queryKey: ["agents"], queryFn: () => get<Agents>("/agents") });

function useAct<T>(run: (what: T) => Promise<unknown>, done?: () => void) {
  const client = useQueryClient();
  const notice = useNotice();
  return useMutation({
    mutationFn: run,
    onSuccess: done,
    onSettled: () => client.invalidateQueries(),
    onError: (e) => notice({ text: e.message, bad: true }),
  });
}

const NAMES: Record<string, string> = {
  codex: "Codex",
  claude_code: "Claude Code",
  anthropic: "Claude API",
  openai: "OpenAI API",
  local: "A local model",
};

/* --- On an item ---------------------------------------------------------- */

/** What a model saw, apart from what the user wrote, with suggestions to take over. */
export function Described({ item }: { item: Item }) {
  const path = `/items/${item.id}/suggestions`;
  const accept = useAct((what: { title?: boolean; tags?: string[] }) => call("POST", path, what));
  const dismiss = useAct((what: { title?: boolean; tags?: string[] }) => call("POST", `${path}/dismiss`, what));
  if (!item.ai) return null;
  const { suggestions, result, provider } = item.ai;
  const suggestion = (text: string, what: { title?: boolean; tags?: string[] }) => (
    <div key={text} className="flex items-center gap-1 rounded-md bg-field py-0.5 pr-0.5 pl-2 text-note">
      <span className="min-w-0 flex-1 break-words">{text}</span>
      <IconButton label={`Accept “${text}”`} onClick={() => accept.mutate(what)}>
        <Check size={13} />
      </IconButton>
      <IconButton label={`Ignore “${text}”`} onClick={() => dismiss.mutate(what)}>
        <X size={13} />
      </IconButton>
    </div>
  );
  return (
    <section aria-label="Described by AI" className="mb-4 rounded-md border border-line p-2.5">
      <h2 className="mb-1 flex items-center gap-1.5 text-note text-quiet">
        <Sparkles size={12} />
        <span className="min-w-0 truncate" title={result.model ?? undefined}>
          Described by {NAMES[provider] ?? provider}
        </span>
      </h2>
      {result.caption && <p className="text-note break-words select-text">{result.caption}</p>}
      {result.summary && result.summary !== result.caption && (
        <p className="mt-1.5 text-note break-words text-quiet select-text">{result.summary}</p>
      )}
      {!!result.key_points.length && (
        <ul className="mt-1.5 list-disc space-y-0.5 pl-4 text-note select-text">
          {result.key_points.map((p, i) => (
            <li key={i}>{p.text}</li>
          ))}
        </ul>
      )}
      {(suggestions.title || !!suggestions.tags.length) && (
        <div className="mt-2 space-y-1">
          <p className="text-small text-quiet">Suggestions</p>
          {suggestions.title && suggestion(suggestions.title, { title: true })}
          <div className="flex flex-wrap gap-1">{suggestions.tags.map((t) => suggestion(t, { tags: [t] }))}</div>
        </div>
      )}
    </section>
  );
}

export function DescribeButton({ item }: { item: Item }) {
  const describe = useAct(() => call("POST", "/describe", { ids: [item.id] }));
  const stage = item.stages.find((s) => s.stage === "understanding");
  const busy = stage?.state === "waiting" || stage?.state === "running";
  if (item.trashed || item.kept_out) return null;
  return (
    <IconButton
      label={busy ? "Waiting for a description" : item.ai ? "Describe again" : "Describe with AI"}
      disabled={busy || describe.isPending}
      onClick={() => describe.mutate(undefined)}
    >
      <Sparkles size={15} />
    </IconButton>
  );
}

/* --- Searching ------------------------------------------------------------ */

/** Turns a sentence into conditions that stay in the search field, to be changed there. */
export function SentenceButton({ text, set }: { text: string; set: (q: string) => void }) {
  const agents = useAgents();
  const find = useAct(async (sentence: string) => {
    const found = await call<{ query: string }>("POST", "/sentence", { text: sentence, today: localDay() });
    set(found.query);
  });
  if (!text.trim() || !agents.data?.settings.provider) return null;
  return (
    <button
      type="button"
      title="Turn the sentence into search conditions. Only the sentence is sent."
      aria-label="Turn the sentence into search conditions"
      disabled={find.isPending}
      onClick={() => find.mutate(text)}
      className="text-quiet hover:text-ink"
    >
      {find.isPending ? <LoaderCircle size={13} className="animate-spin" /> : <WandSparkles size={13} />}
    </button>
  );
}

/* --- Asking to see an original -------------------------------------------- */

export function ApprovalDialog() {
  const dialog = useRef<HTMLDialogElement>(null);
  const open = useQuery({ queryKey: ["approvals"], queryFn: () => get<Approval[]>("/approvals"), refetchInterval: 3000 });
  const answer = useAct((what: { id: string; allow: boolean }) =>
    call("POST", `/approvals/${what.id}`, { allow: what.allow }),
  );
  const first = open.data?.[0];
  useEffect(() => {
    if (first && !dialog.current?.open) dialog.current?.showModal();
  }, [first]);
  if (!first) return null;
  const reply = (allow: boolean) => answer.mutate({ id: first.id, allow });
  return (
    <dialog
      ref={dialog}
      aria-label={`${first.who} asks to see an image`}
      // Closing the window means no.
      onCancel={() => reply(false)}
      className="w-100 rounded-lg border border-line bg-ground p-4 text-ink shadow-2xl"
    >
      <h2 className="text-title font-semibold">{first.who} asks to see this image</h2>
      <img
        src={thumbnailUrl(first.item.id)}
        alt=""
        className="my-3 max-h-60 w-full rounded-md border border-line bg-field object-contain"
      />
      <p className="truncate font-medium">{first.item.title}</p>
      <blockquote className="mt-1.5 rounded-md bg-field px-2.5 py-1.5 text-note break-words">“{first.reason}”</blockquote>
      <p className="mt-2 text-note text-quiet">
        The original goes to {first.who} once, and from there to its provider.
      </p>
      <div className="mt-3 flex justify-end gap-2">
        <Button autoFocus onClick={() => reply(false)}>
          Don't Allow
        </Button>
        <Button primary onClick={() => reply(true)}>
          Allow Once
        </Button>
      </div>
    </dialog>
  );
}

/* --- Settings ------------------------------------------------------------- */

function Command({ text, children }: { text: string; children?: ReactNode }) {
  const notice = useNotice();
  return (
    <div className="space-y-1 py-2.5 text-note">
      <div className="flex items-start gap-2">
        <code className="min-w-0 flex-1 rounded-md bg-field px-2 py-1.5 font-mono break-all select-all">{text}</code>
        <IconButton
          label="Copy the command"
          onClick={() =>
            navigator.clipboard.writeText(text).then(
              () => notice({ text: "Command copied" }),
              (e: Error) => notice({ text: e.message, bad: true }),
            )
          }
        >
          <Copy size={14} />
        </IconButton>
      </div>
      <p className="text-quiet">{children}</p>
    </div>
  );
}

function KeyForm({ provider, save }: { provider: string; save: (what: { provider: string; key: string }) => void }) {
  const [key, setKey] = useState("");
  return (
    <form
      className="flex gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        save({ provider, key });
        setKey("");
      }}
    >
      <input
        type="password"
        autoComplete="off"
        aria-label={`API key for ${NAMES[provider]}`}
        placeholder="API key"
        value={key}
        onChange={(e) => setKey(e.target.value)}
        className="h-6 w-44 rounded-md bg-field px-2 placeholder:text-quiet"
      />
      <Button type="submit" disabled={!key.trim()}>
        Save
      </Button>
    </form>
  );
}

function Field(props: { label: string; value: string; placeholder: string; save: (v: string) => void; className?: string }) {
  const [text, setText] = useState(props.value);
  useEffect(() => setText(props.value), [props.value]);
  return (
    <input
      aria-label={props.label}
      placeholder={props.placeholder}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => text !== props.value && props.save(text)}
      onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && e.currentTarget.blur()}
      className={cx("h-6 rounded-md bg-field px-2 placeholder:text-quiet", props.className ?? "w-44")}
    />
  );
}

const LOG_WORDS: Record<string, string> = {
  search: "searched",
  list: "listed recent items",
  read: "read",
  "ask for original": "asked to see an image",
  "see original": "saw the original of",
  "see new capture": "saw the new capture",
  suggest: "left suggestions for",
  describe: "described",
  "take work": "took waiting captures",
};

function AccessLog() {
  const [all, setAll] = useState(false);
  const log = useQuery({
    queryKey: ["log"],
    queryFn: () => get<{ at: string; who: string; action: string; detail: string; found: number | null }[]>("/agents/log"),
    refetchInterval: 5000,
  });
  if (!log.data?.length) return null;
  const local = (at: string) => {
    const time = new Date(at);
    const day = localDay(time);
    const hour = time.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
    return day === localDay() ? hour : `${dayName(day)}, ${hour}`;
  };
  return (
    <Group title="What agents did" note="This list stays on this Mac.">
      <ul className="max-h-80 overflow-y-auto py-2 text-note">
        {log.data.slice(0, all ? undefined : 6).map((l, i) => (
          <li key={i} className="flex gap-3 py-0.5">
            <span className="min-w-0 flex-1 truncate" title={l.detail}>
              {l.who} {LOG_WORDS[l.action] ?? l.action} {l.detail && <span className="text-quiet">{l.detail}</span>}
              {l.found != null && <span className="text-quiet"> · {l.found}</span>}
            </span>
            <time className="text-quiet tabular-nums">{local(l.at)}</time>
          </li>
        ))}
      </ul>
      {!all && log.data.length > 6 && (
        <div className="py-2">
          <Button onClick={() => setAll(true)}>Show More</Button>
        </div>
      )}
    </Group>
  );
}

export function AgentSection({ waiting, changed }: { waiting: number; changed: () => void }) {
  const agents = useAgents();
  const folders = useQuery({ queryKey: ["folders"], queryFn: () => get<string[]>("/folders") });
  const [commands, setCommands] = useState<Record<string, string>>({});
  const settings = agents.data?.settings;
  const change = useAct((next: Partial<AgentSettings>) => call("PUT", "/agents", { ...settings, ...next }));
  const saveKey = useAct((what: { provider: string; key: string }) =>
    call("PUT", `/agents/key/${what.provider}`, { key: what.key }),
  );
  const removeKey = useAct((provider: string) => call("DELETE", `/agents/key/${provider}`));
  const keep = useAct((what: { path: string; private: boolean }) => call("PUT", "/private-folders", what));
  const connect = useAct(async (agent: string) => {
    const made = await call<{ command: string }>("POST", `/agents/connect/${agent}`);
    setCommands((all) => ({ ...all, [agent]: made.command }));
  }, changed);
  if (!agents.data || !settings) return null;
  const { providers, usage, private_folders } = agents.data;
  const provider = (id: string) => providers.find((p) => p.id === id);
  const use = (id: string) => (
    <Switch
      label={`Let ${NAMES[id]} describe images`}
      on={settings.provider === id}
      disabled={!provider(id)?.ready || change.isPending || (id === "local" && !settings.model && settings.provider !== id)}
      set={(on) => change.mutate({ provider: on ? id : null, ...(id !== "local" && settings.provider === "local" && { model: null }) })}
    />
  );
  const keyed = (id: string, detail: string) => (
    <Setting name={NAMES[id]!} detail={detail}>
      {provider(id)?.has_key ? (
        <>
          <Button onClick={() => removeKey.mutate(id)}>Remove Key</Button>
          {use(id)}
        </>
      ) : (
        <KeyForm provider={id} save={saveKey.mutate} />
      )}
    </Setting>
  );
  const free = (folders.data ?? []).filter((f) => !private_folders.includes(f));
  return (
    <>
      <Group
        title="Your subscriptions"
        note="Cerebri uses the sign-in these programs already have and never reads it. Describing an image sends it to the provider."
      >
        <Setting
          name="Codex"
          detail={provider("codex")?.why_not ?? "Describes images by itself, on your ChatGPT plan, with the small model Luna"}
        >
          {use("codex")}
        </Setting>
        {provider("claude_code")?.ready && (
          <Setting name="Claude Code" detail="Describes images by itself, on your Claude plan, with Haiku">
            {use("claude_code")}
          </Setting>
        )}
        <Setting name="Plugin for Claude Code" detail="Find and organize from inside Claude Code, on your Claude plan">
          <Button onClick={() => connect.mutate("claude-code")}>Connect</Button>
        </Setting>
        {commands["claude-code"] && (
          <Command text={commands["claude-code"]}>
            Run this in a terminal. Then type <code className="font-mono">/loop 15m /cerebri:organize-captures</code> in Claude
            Code to describe new captures in the background.
          </Command>
        )}
        <Setting name="Plugin for Codex" detail="Find and organize from inside Codex">
          <Button onClick={() => connect.mutate("codex")}>Connect</Button>
        </Setting>
        {commands.codex && <Command text={commands.codex}>Run this in a terminal, then start Codex again.</Command>}
      </Group>

      <Group
        title="Without an agent app"
        note={
          usage.calls
            ? `This month: ${usage.calls} questions, about ${(usage.tokens_in + usage.tokens_out).toLocaleString("en-US")} tokens. Keys are kept in the Keychain.`
            : "Keys are kept in the Keychain. Your provider bills you for what is used."
        }
      >
        {keyed("anthropic", "Claude Haiku 5.5")}
        {keyed("openai", "GPT-6 Luna")}
        <Setting name="Local model" detail="Ollama, LM Studio and others. Images stay on this Mac.">
          <Field
            label="Address of the local model"
            placeholder="http://127.0.0.1:11434/v1"
            value={settings.address ?? ""}
            save={(v) => change.mutate({ address: v.trim() || null })}
          />
          <Field
            label="Name of the local model"
            placeholder="Model name"
            className="w-28"
            value={settings.model ?? ""}
            save={(v) => change.mutate({ model: v.trim() || null })}
          />
          {use("local")}
        </Setting>
        <Setting name="Monthly limit" detail="Cerebri stops asking models after this many images or sentences">
          <Field
            label="Monthly limit"
            placeholder="No limit"
            className="w-20 text-right"
            value={settings.monthly_limit?.toString() ?? ""}
            save={(v) => change.mutate({ monthly_limit: /^\d+$/.test(v.trim()) ? Number(v) : null })}
          />
        </Setting>
      </Group>

      <Group title="New captures">
        <Setting name="Waiting for a description" detail={waiting ? undefined : "Nothing waits"}>
          {!!waiting && <span className="tabular-nums">{waiting}</span>}
          <Button onClick={() => change.mutate({ paused: !settings.paused })}>{settings.paused ? "Resume" : "Pause"}</Button>
        </Setting>
        <Setting
          name="Describe every capture"
          detail="Off: only what you save on purpose, with the bookmark button or ⌘D in Oculi"
        >
          <Switch
            label="Describe every capture"
            on={settings.every_capture}
            set={(every_capture) => change.mutate({ every_capture })}
          />
        </Setting>
        <Setting
          name="Let plugins see new captures"
          detail="Off: they get the recognised text only. Images saved before you turn this on stay closed."
        >
          <Switch
            label="Let plugins see new captures"
            on={settings.images_since_ms != null}
            set={(on) => change.mutate({ images_since_ms: on ? Date.now() : null })}
          />
        </Setting>
      </Group>

      <Group title="Kept from agents" note="For agents, items in these folders do not exist. You still find them.">
        {private_folders.map((path) => (
          <Setting key={path} name={path}>
            <Button onClick={() => keep.mutate({ path, private: false })}>Remove</Button>
          </Setting>
        ))}
        <Setting name="Add a folder">
          <select
            aria-label="Add a folder"
            value=""
            onChange={(e) => e.target.value && keep.mutate({ path: e.target.value, private: true })}
            className="h-6 max-w-60 rounded-md bg-field px-1.5"
          >
            <option value="">Choose…</option>
            {free.map((f) => (
              <option key={f}>{f}</option>
            ))}
          </select>
        </Setting>
      </Group>
      <AccessLog />
    </>
  );
}
