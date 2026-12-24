# Saving and indexing images

**Save first, understand later.** Nothing in this file may delay a capture or
lose one.

## What is processed

| Capture in Oculi | Saved | Text read on this Mac | Sent to a model |
|---|---|---|---|
| Cancelled with Esc | no | no | no |
| Finished (copied, saved or pinned), automatic saving on | yes | yes | yes, if a provider is on |
| Saved on purpose (⌘D or the bookmark button) | yes | yes | yes, if a provider is on |

Decided 2026-12-24: every image is described, also those saved before, because questions
are answered from the index. "Describe every image" in Settings turns that off; then only
what was saved on purpose goes to a model, and any item can be sent by selecting it. Oculi
marks the difference with `source.intent`: `automatic` or `explicit`.

## Stages

| # | Stage | Needs | Phase |
|---|---|---|---|
| 1 | Store the original and its row; only now answer the client | – | B |
| 2 | SHA-256 (while storing) and perceptual hash | – | B |
| 3 | Thumbnail | – | B |
| 4 | Size, type, colour profile, up to 6 dominant colours with their share | – | B |
| 5 | Text recognition and language | Apple Vision | B |
| 6 | Structured understanding | vision provider | C |
| 7 | Text embeddings | embedding model on this Mac | C |
| 8 | Image embeddings | to be judged | – |
| 9 | Related items | 2, 7 | C |

A link has two stages instead of 2 to 5: `snapshot`, which keeps the page as one file
(architecture.md), and before it `page`, which fetches it and keeps title,
description, main text and preview image.

Stages 2 to 5 run at once. Stage 6 waits for 5, because recognised text helps the
model. Each stage updates the index in the transaction that stores its result, so
the two cannot disagree and an item is findable by its text before any model has
seen it.

Each stage is a job of its own: `waiting` `running` `done` `failed` `skipped`
`cancelled`, with attempts, last error and times. A stage can be run again for
one item or for all; the key is (item, stage, provider, model, schema version,
prompt version), so a repeat replaces its own earlier result and nothing else.

## Metadata

Seven groups, stored apart. Nothing in a lower group overwrites a higher one.

| Group | Fields |
|---|---|
| User | title, notes, tags, highlights, annotations |
| Source | client, application, window title, URL, file, page, words taken, how each was seen, extra, capture time with offset, device, intent |
| Asset | media type, width, height, bytes, SHA-256, perceptual hash, colours, files |
| Extracted | recognised lines with boxes, document text, language |
| AI | see below |
| Search | text embeddings, image embeddings if used, related items |
| Processing | stage, provider, model, schema version, prompt version, duration, status |

The title shown is the user's, else the AI title, else `Capture 21:30`. Application and
window title go to the model with the image, and are searched as `source`: often they are
the only words about a figure. Device and URL are not sent with it.

### AI result, schema version 1

```text
title          string, up to 80 characters
caption        string, one sentence: what is visible
summary        string | null
content_type   photo | ui | paper | figure | code | terminal | formula | webpage | design | document | other
topics[]  tags[]  keywords[]  entities[]  objects[]
visual_style   string | null
layout         string | null
search_aliases[]   other words a person might search, in Chinese and English
key_points[]   { text, from: "image" | "text" }
```

- Unknown is `null` or an empty list. The prompt says so, and empty is a valid
  answer. Nothing is guessed from a file name.
- Output that does not match the schema is a failed job, not a partial result.
- The prompt carries the tags already used on similar items and asks the model to
  reuse them first, so `k8s` and `Kubernetes` do not both appear.
- AI titles, captions and aliases are searchable at once and labelled as AI. Tags
  become the user's only when accepted.
- A correction by the user goes to the User group and survives every re-run.

One general analyser comes first. The kinds in `content_type` are recorded from
the start, so a special analyser for, say, formulas can be added when searches
are shown to fail without it.

## Providers

Five interfaces, each replaceable on its own. A provider states what it can do:
image input, structured output, context size, runs unattended, where data goes.

| Interface | First implementation | Others |
|---|---|---|
| `OcrProvider` | Apple Vision | a vision model, for hard images |
| `VisionProvider` | the subscription queue in agents.md: Claude Code with Haiku, Codex with Luna | Haiku or Luna by API key, a local model |
| `TextEmbeddingProvider` | a small multilingual model on this Mac | an API |
| `ImageEmbeddingProvider` | none | a local CLIP-style model |
| `DeepAgentProvider` | `CodexAppServerAdapter`, `ClaudeCodeCliAdapter` | the pull queue in agents.md |

**Subscriptions first.** The user's Claude or ChatGPT plan does stage 6 through
their own Claude Code or Codex. An API key is an option, for results right after
each capture. Haiku and Luna are compared on the test set.

**Luna.** Its model page lists text and image input and structured outputs [1].
Two ways in: an API key, or a ChatGPT plan through Sign in with ChatGPT, which
accepts images when the chosen model does [2]. Whether a given plan offers Luna
is read from the model list at sign-in. Quality on real Chinese and English
captures is measured before it becomes the default.

**Haiku.** `claude-haiku-5-5` takes images and returns JSON that follows a schema
(`output_config.format`) [7][8]. Called over HTTPS with the user's API key, since
there is no official Rust SDK. To get right:

- Thinking is on by default and billed as output: start at `effort: "low"`.
- The schema may not contain length or number limits, so "up to 80 characters"
  goes in the description and Cerebri checks it afterwards.
- `stop_reason` is read first: `refusal` and `max_tokens` are failed jobs.
- "Analyse older images" can use the batch API at half price.
- With a Claude subscription instead of a key, Haiku is reachable only through
  Claude Code: the pull queue, or the adapter below under its limits.

**Cost.** Both models list $0.10 per million input tokens and $0.50 output
(2026-12-16). Haiku counts an image as ⌈w/28⌉ × ⌈h/28⌉ tokens, 4,784 at most. With
an assumed 6,000 tokens in and 800 out, 1,000 captures cost about $1, or $0.50 in
a batch. An estimate, to be replaced by measured use.

**Embeddings.** Subscriptions are not assumed to include them. The ones built into
macOS were tried on 2026-12-16 with five descriptions and ten searches, half of them
Chinese: 3 to 5 right, against 2 by chance. Not used. Until a better model is chosen
by the test below, meaning is covered by `search_aliases` and by the synonyms that
sentence search adds. A multilingual model would be a download of over 100 MB.

### CodexAppServerAdapter

Runs `codex app-server` over stdio and speaks its JSON-RPC protocol [3].

- Sign-in: Codex's own. Cerebri never reads `~/.codex/auth.json`. Passing a Sign in
  with ChatGPT token [4] comes later.
- A task: `thread/start`, then `turn/start` with a `localImage` input and an
  `outputSchema`. Only `turn/completed` with status `completed` counts.
- Read-only sandbox, approvals refused, an empty working directory holding copies
  of the images of this batch.
- Commands, web search, plugins and the person's other MCP servers are switched off.
  One process for each question, about 6 seconds with Luna on 2026-12-16.
- For open-source, locally run use. A commercial or hosted Cerebri needs OpenAI's
  approval first.

### ClaudeCodeCliAdapter

Runs the installed, unmodified `claude` program in print mode [5].

- `claude -p --output-format json --json-schema … --tools "" --strict-mcp-config
  --no-session-persistence`, images as `stream-json` input. With no tools, text in
  an image has nothing to act on. The exact combination is tested in phase C.
- **API key:** adds `--bare`, which uses only `ANTHROPIC_API_KEY`, and
  `--max-budget-usd`. Clearly allowed.
- **Claude subscription:** the person's own sign-in in their own Claude Code.
  Anthropic's page both forbids third parties to route requests through plan
  credentials for their users and allows running the unmodified program signed in
  by the user, under its commercial terms [6]. Until Anthropic confirms which
  applies, this mode is built but off unless `CEREBRI_RUN_CLAUDE_CODE` is set. The pull queue in
  agents.md gives the same result with the subscription and has no such question.
- Cerebri never offers Claude login and never reads or stores its credentials.

Both adapters are optional, for batches, sorting, research and knowledge work.
Routine understanding of a new image uses the light vision provider.

## Search

| Part | How | Phase |
|---|---|---|
| Full text | FTS5 with prepared Chinese (architecture.md), with where an item was saved from | B |
| Filters | kind, date, source, folder, tag, content type | B |
| Colour | distance in OKLab to the stored dominant colours | B |
| Near-identical images | distance between perceptual hashes | B |
| Meaning | text embeddings of caption, summary, aliases, recognised text | C |
| Topics and entities | from the AI group | C |
| Similar looking | image embeddings, if they prove needed | – |

Full text and meaning are merged by reciprocal rank fusion, then filters apply.
Every result says which part found it. Vectors are kept in SQLite; up to about
100,000 items a plain scan is the first thing to try.

All indexes rebuild from originals, extracted text and stored metadata, without
calling a model again.

## Test set

Fixed before phase C, so that choices rest on numbers: at least 100 of the
owner's own captures, kept out of the repository, and 50 searches in Chinese and
English with the expected image. Measured: found in the first 5, for full text
alone, with captions, and with embeddings. Image embeddings and special
analysers are added only if this set shows a gap.

## Accepted when

A capture saved from Oculi:

- [ ] is on disk before Oculi gets its answer
- [ ] appears in the library without waiting for a model
- [ ] is found by the text in it
- [ ] gets title, caption, summary and tags when a provider is available
- [ ] is found by a description and by a related idea
- [ ] stays usable when every model fails
- [ ] can be corrected by hand and indexed again, keeping the correction
- [ ] still has the SHA-256 it arrived with

No knowledge graph before all eight hold.

1. <https://developers.openai.com/api/docs/models/gpt-6-luna.md>
2. <https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations.md>
3. <https://developers.openai.com/codex/app-server.md>
4. <https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server.md>
5. <https://code.claude.com/docs/en/headless.md>
6. <https://code.claude.com/docs/en/legal-and-compliance.md>
7. <https://platform.claude.com/docs/en/build-with-claude/vision.md>
8. <https://platform.claude.com/docs/en/build-with-claude/structured-outputs.md>
