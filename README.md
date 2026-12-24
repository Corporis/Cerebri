<p align="center">
  <img src="web/public/logo.png" alt="" width="112" />
</p>

<h1 align="center">Cerebri</h1>

<p align="center">
  <strong>Oculi captures. Cerebri remembers.</strong><br />
  Your screenshots, pages, PDFs and notes, kept on your Mac and found again by what is written in them.
</p>

<p align="center">
  <a href="#get-cerebri">Get Cerebri</a> ·
  <a href="#search-what-is-inside">Search</a> ·
  <a href="#with-an-agent-if-you-want-one">Agents</a> ·
  <a href="./LICENSE">MIT</a>
</p>

<p align="center">
  <img src="docs/media/cerebri.gif" alt="The library, a search for chains finding a whiteboard photo and a PDF, and the PDF opened" width="100%" />
</p>

---

## Everything you meant to look at again

Screenshots pile up on the desktop, tabs stay open for weeks, and the PDF you
read last month is somewhere in Downloads. Cerebri is one place for all of it: a
library of captures, images, web pages, PDFs and notes that files itself by
day, into ordinary folders you can open in Finder.

<p align="center">
  <img src="docs/media/library.png" alt="The library: a chart, a terminal, a whiteboard, a PDF and a note" width="100%" />
</p>

## Search what is inside

The text in every image and page is read on your Mac, Chinese included, so a
photo of a whiteboard is found by what is written on it. Search the way you
think: words, `OR`, `-without`, `"a phrase"`, or `kind:` `type:` `tag:` `app:`
`color:` `from:` `to:`.

<p align="center">
  <img src="docs/media/search.png" alt="A search for chains finds the word in a whiteboard photo and in a PDF" width="100%" />
</p>

## Keep the page, not just the link

A web page is kept as readable text and as one file that looks like the
original, so it is still there when the site is not. Pages behind a login come
in through [SingleFile](https://github.com/gildas-lormeau/SingleFile). Highlight
what matters in a page, a note or a PDF in four colours; tag, collect and
archive; and every item remembers where it came from.

<p align="center">
  <img src="docs/media/item.png" alt="A PDF opened, with its notes, collections, tags and source beside it" width="100%" />
</p>

## Select and delete items

Click a check circle or ⌘-click an item to select it. Shift-click extends the
selection to another item. ⌘A selects all loaded items in the current view.
Press Delete to move the selection to the Trash, or Esc to clear it. A right
click on an item opens, archives or deletes it, or the whole selection if it is
part of one. Use Undo to reverse a deletion or Put Back in the Trash to restore
individual items.

## The Corporis family

- **[Hepatis](https://github.com/Corporis/Hepatis)** records clipboard history.
  Press **⇧⌘C** to run the post-copy hook on the current copy.
- **[Oculi](https://github.com/Corporis/Oculi)** copies a screenshot with Return.
  Press **⇧⌘C** afterwards to send that screenshot to the library.
- **Zotero.** Turn it on in Settings and your highlights come in with their PDF
  and page, through Zotero's own local API.
- Anything else can save here through the [public API](spec/api-v1.yaml).

## With an agent, if you want one

Codex, Claude Code, an API key or a model on your Mac can describe your images
and answer questions about what you saved. Nothing is sent anywhere until you turn something on. Agents get text,
see an original only after you allow it, once, never see the folders you keep
from them, and Settings lists everything they did.

To search the library from inside an agent, add Cerebri to it as an MCP server:

```sh
codex mcp add cerebri -- /Applications/Cerebri.app/Contents/MacOS/cerebri mcp --as codex
claude mcp add -s user cerebri -- /Applications/Cerebri.app/Contents/MacOS/cerebri mcp --as claude-code
```

The folders in [`skills`](skills) are optional: copied to `~/.claude/skills` or
`~/.agents/skills`, they find an image from a description or describe what waits.

<p align="center">
  <img src="docs/media/settings.png" alt="Settings: the local service, subscriptions and API keys, and what new captures may be described" width="100%" />
</p>

## Get Cerebri

Cerebri is early, and macOS only. Build it from source, with
[Rust](https://rustup.rs), Node.js and the Xcode command line tools:

```sh
git clone https://github.com/Corporis/Cerebri.git && cd Cerebri
scripts/bundle.sh && open build/Cerebri.app
```

GPUI owns the main and Settings windows. Wry embeds the React interface in each.
Closing the window leaves Cerebri in the menu bar, so captures still arrive.
Click the icon to bring the library forward. Right-click for Settings and other commands.
Files go to `~/Pictures/Cerebri`, the database to
`~/Library/Application Support/Cerebri`.

On first launch, Cerebri installs `post-copy.cerebri` in the Hepatis scripts
folder. Ordinary copies stay in history. Remove the script from Hepatis ›
Settings › Hooks › Open Folder to disable this integration.

After a regular copy, choose **File → Import from Clipboard** or right-click
Cerebri’s menu bar icon and choose the same action. It imports only the first
item currently on the system clipboard and works without Hepatis.

For SingleFile, upload to `http://127.0.0.1:4690/api/v1/pages/singlefile` with a
token from Settings (fields `file` and `url`), or drop its file onto the window.

From a terminal, while Cerebri runs (`Cerebri.app/Contents/MacOS/cerebri`):

```sh
cerebri add screenshot.png https://example.com "a note"
cerebri search '(海报 OR poster) color:orange from:2026-12-07'
cerebri import bookmarks.html     # from any browser, or a Karakeep export (JSON)
cerebri export ~/Desktop          # originals, saved pages, Markdown and JSON
cerebri backup /Volumes/Disk      # a copy, checked by restoring it
```

To run it in a browser instead of the app: `(cd web && npm ci && npm run build)`,
`cargo build --release`, then `./target/release/cerebri` and, in a second
terminal, `./target/release/cerebri open`.

## For developers and agents

Every picture on this page comes from the running service over sample files:
`python3 scripts/readme_media.py` starts `cerebri` in a temporary place, adds
them, and takes each view with headless Chrome through a sign-in link that
lands on it, `#key=…&to=/library?q=chains`, which an agent can use the same
way. The specification and how to check it are in
[Developing Cerebri](docs/development.md).

Features were compared with [Karakeep](https://github.com/karakeep-app/karakeep)
at `27bf814d`, for documentation and visible behaviour only: Karakeep is
AGPL-3.0 and Cerebri is MIT, so no code, styles, icons, text or schema are
copied.

[MIT License](./LICENSE)
