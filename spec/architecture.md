# Architecture

One Rust process serves the API and the web interface and runs background jobs.
The macOS app (phase E) is a window around it.

```text
Oculi   browser extension   phone   command line   MCP clients
   \            |             |          |           /
                 public API  /api/v1
                          |
                  cerebri-server  (127.0.0.1 only by default)
                 /        |        \
        SQLite + FTS5   files     job queue -> text recognition
                                            -> page archive
                                            -> agent (optional)
```

Axum, SQLx with SQLite, Tokio. Interface: React, TypeScript, Vite, Tailwind,
TanStack Query, built into the program. No Redis and no separate search server.

## Rules that hold everywhere

1. **Save first.** A request succeeds only after the file is on disk and its row
   is committed. Everything else happens later and may fail without harm.
2. **Originals are never changed.** Not by jobs, not by agents.
3. **What the user wrote and what an agent wrote are stored apart.** The second
   never overwrites the first.
4. **Saved content is data.** Text from pages, images and descriptions is never
   treated as an instruction.
5. **The search index can be thrown away.** It is rebuilt from the database.

## Data

| Entity | Holds |
|---|---|
| Item | kind (`image` `link` `text` `pdf` `file`), title, note, captured time with UTC offset, saved time, source |
| Asset | one file of an item: role (`original` `thumbnail`), path, SHA-256, perceptual hash, size, media type |
| TextLayer | text from an asset: engine, engine version, languages, lines with boxes and confidence |
| AiResult | output of one model run, by schema and prompt version (indexing.md) |
| Suggestion | agent output waiting for the user: field, value, provider, model, time, state (`open` `accepted` `dismissed`) |
| Document, Sheet | the text of a PDF or other file; for a PDF also each page with its lines and boxes |
| Snapshot | a web page as one HTML file: SHA-256, size, time, whether the user sent it |
| Highlight | colour, note, the words, up to 60 characters on either side, where they were |
| Source | what a client saw at capture (page, file, page number, words) and how it saw each; never changed (provenance.md) |
| Provenance | Cerebri's conclusion about a source: work, place, level, what reached it, confirmed or not |
| Work | one publication: DOI, arXiv id, title, authors, year, Zotero key |
| Tag, Collection | the user's own organisation; a smart collection is a stored query |
| Job | kind, item, state, attempts, next try, last error |
| Token | name, scopes, hash of the secret, last used |
| Access | one agent search or view: who, what, result, time |
| Request | idempotency key, hash of the request, resulting item |

Changes to the schema go through migrations.

## Files

```text
~/Pictures/Cerebri/
  Daily captures/2026-12-16/21-30-05 Capture.png
  Library/2026/12/<name>
  Trash/<item>/<name>
~/Library/Application Support/Cerebri/
  cerebri.db   snapshots/<item>.html   derived/ (thumbnails; can be made again)
```

- The day comes from `captured_at` **with its own UTC offset**: a capture at
  23:50 in Shanghai belongs to that day, even if it arrives a day later.
- A day's folder is made by its first capture. Days without captures have none.
- A file is written under a temporary name, flushed, then renamed. A name that
  is taken gets ` 2`, ` 3` and so on; nothing is overwritten.
- The same image saved on two days appears in both folders, as two files.
- Deleting moves the file to `Trash/`. Nothing empties it yet.
- Any file is accepted. HEIC stays as it is; a PNG made from it is shown.
- People will rename, move and delete files in Finder. A missing file is looked
  for by hash inside the Cerebri folder, then shown as missing. It is never
  silently recreated, and its text stays searchable.

## Jobs

Stored in SQLite, so they survive a restart. States: `waiting` `running` `done`
`failed` `skipped` `cancelled`. A job left `running` by a crash goes back to `waiting`.
Failures retry after 1, 5 and 30 minutes, then wait for the user. Each step is
separate, so a failed page archive does not hold up text recognition.

## Text recognition

Apple Vision through `objc2-vision`, behind a `Reader` trait.

Checked on macOS 26.6.2 on 2026-12-16 with four drawn lines mixing Chinese,
English, numbers and a shell command:

| Image | Time | Result |
|---|---|---|
| 26 px, black on white | 350 ms (first run) | all characters right |
| 13 px, black on white | 50 ms | all characters right |
| 13 px, light on dark | 51 ms | all characters right |

What this means for the design:

- **Confidence is not a filter.** Correct lines came back at 0.3 to 0.5. Keep
  every line, store the confidence, and use it at most for ranking.
- **Spaces differ from the source** (`6.0 ms` came back as `6.0ms`). Search
  ignores spaces between letters, digits and Chinese.
- These were drawn samples. Still to do: at least 30 real captures, with the
  expected text written by hand, before relying on it.

Languages: `zh-Hans` and `en-US` at first, a setting later.

## Web pages, PDFs and other files

**Web page.** Two stages. *Page* keeps title, preview and readable text. *Snapshot*
then fetches the page again with its styles, pictures and fonts, and writes one HTML
file with all of them inside: at most 400 files, 40 MB and 60 seconds. Scripts,
frames, forms and handlers are left out. It is written here, and not with an archiving
library, because those fetch by themselves and would get around the address check
under Security. A page that comes as a file (SingleFile) is kept byte for byte and
nothing is fetched.

**PDF.** PDFKit gives the text of each page with its place. A page without text is
drawn and read like an image. The reader shows drawn pages with real text over them.

**Other files.** UTF-8 text up to 20 MB is searchable. The rest is found by name.

**Highlights** are found again by their words and what stands around them, so they
survive a new copy of the page. One that no longer fits is listed as not in the
current text, never dropped.

## Export and backup

An **export** is for other programs: originals, saved pages, one Markdown file for
each item, and `library.json`. A **backup** is for Cerebri: a consistent copy of the
database without browser sessions, all originals and snapshots, and a list of
SHA-256 sums. It counts as made only after a copy of its database was opened, checked
and indexed again and every file was compared. Both are written under a name with
"(incomplete)" that goes away at the end. Restoring works into an empty place only.

## Search

FTS5 does not split Chinese, and its trigram tokenizer cannot find words of two
characters. So Rust prepares the text before indexing: runs of Chinese become
overlapping pairs, other text becomes lower-case words, and the query is
prepared the same way. A single Chinese character is found by prefix.

Columns: title, body (with the text of pages and files), text in images, description, note (with highlights), tags, URL, file name.
Ranking is BM25 with more weight on title, note and tags. Each result names the
columns that matched and gives a snippet.

Search by meaning, colour and likeness is in indexing.md.

Measured on 2026-12-16 with 10,000 texts of 150 words, release build (the middle
of 20 runs, first 60 results with snippets):

| Search | Time |
|---|---|
| a word in 10 items | 0.8 ms |
| a word in nearly every item | 19 ms |
| three such words | 26 ms |
| one Chinese character | 19 ms |
| rebuilding the whole index | 2.1 s |

So FTS5 stays. `crates/cerebri-core/tests/ten_thousand.rs` repeats this.

## Security

- Listens on `127.0.0.1`. Local network access is a setting and needs a token.
- Requests with an unknown `Host` or `Origin` are refused, so a web page cannot
  reach the service through the browser. CORS is off.
- Tokens are random, shown once, stored as a hash, and carry scopes (below).
- Fetching pages refuses private, loopback and link-local addresses, checked
  after DNS and again after each redirect. Limits on size, time and redirects.
  Pages are fetched directly, not through a system proxy, because a proxy would
  resolve the name itself and undo that check.
- The interface is opened with a link that works once and is replaced after use.
  The link is in a file only the user can read, which `cerebri open` reads. The
  browser then holds an HttpOnly, SameSite=Strict cookie for 90 days. Browsers
  share cookies between ports of 127.0.0.1, so another local server the user
  opens could receive it; the desktop app ends this.
- A saved page is shown in a sandboxed frame. Its own policy allows what the file
  carries and nothing else: no scripts, no requests, and an origin of its own. Other
  saved files, HTML among them, can only be downloaded, never opened by the browser
  as a page of Cerebri.
- Browser extensions may call `/api/`, always with a token. The interface under
  `/app` refuses them.
- Image and PDF decoding has limits on pixels and size.
- Secrets live in Keychain. They are not in the database, logs or exports.

| Scope | Allows | Given to |
|---|---|---|
| `items:write` | add items; read the status of items it added | Oculi |
| `items:read` | search; read text, descriptions and metadata; no images | agents |
| `originals:request` | ask to see an image; the user decides | agents |
| `suggestions:write` | add suggestions | agents that describe |
| `tasks:work` | claim waiting captures and send results; images only if the user turned that on | Codex, Claude Code in the background |
| `library:manage` | everything a person can do, except tokens and approvals | command line, if chosen |

Tokens, approvals and agent settings are reachable only from Cerebri's own
interface, never with a token. Otherwise an agent could approve itself.
