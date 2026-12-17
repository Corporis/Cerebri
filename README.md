<p align="center"><img src="web/public/logo.png" width="112" alt=""></p>
<h1 align="center">Cerebri</h1>
<p align="center"><b>Oculi captures. Cerebri remembers.</b></p>

Cerebri keeps your screenshots, images, web pages, PDFs and notes on your Mac,
reads the text in them, and finds them again.

![The library: captures, pages and a note in a grid](docs/library.png)

- **Searches inside images.** Text is read on your Mac, Chinese included.
- **Keeps the whole page.** Readable text, and one file that looks like the original.
- **Files captures by day** into ordinary folders you can open in Finder.
- **Highlights, tags, collections, archive**, and everything exports again.
- **Works with an agent you choose.** Codex, Claude Code, an API key or a local
  model can describe images and find them from a sentence. Off until you turn it on.

> Early, and macOS only for now. There is no download yet: build it as below.

## Install

Needs macOS, [Rust](https://rustup.rs), Node.js and the Xcode command line tools.

```sh
git clone https://github.com/Corporis/Cerebri.git
cd Cerebri
scripts/bundle.sh                 # makes build/Cerebri.app
open build/Cerebri.app            # or drag it to Applications first
```

Closing the window leaves Cerebri in the menu bar, so that captures still arrive.
To run it in a browser instead:

```sh
(cd web && npm ci && npm run build)
cargo build --release
./target/release/cerebri          # runs until Ctrl+C
./target/release/cerebri open     # in a second terminal: opens it signed in
```

The commands below are written `cerebri`; that is `./target/release/cerebri`, or
`Cerebri.app/Contents/MacOS/cerebri` in the app.

Files go to `~/Pictures/Cerebri`, the database to
`~/Library/Application Support/Cerebri`.

## Captures from Oculi

[Oculi](https://github.com/Corporis/Oculi) takes the screenshots. To have them
saved here by themselves:

1. In Cerebri, open **Settings**, create a token and press **Copy Connection**.
2. In Oculi's menu, choose **Cerebri › Connect from Clipboard**.

While Cerebri is closed, captures wait in Oculi and arrive once it is open. Any
other app can do the same through the [public API](spec/api-v1.yaml).

## Reading and organizing

- A web page is kept as readable text and as one file that looks like the page.
  For pages behind a login, set the [SingleFile](https://github.com/gildas-lormeau/SingleFile)
  extension to upload to `http://127.0.0.1:4690/api/v1/pages/singlefile` with a token
  from Settings (fields `file` and `url`), or drop its file onto the window.
- Select text in a page, note or PDF to highlight it in one of four colors.
- Point at a card and tick it to select several, then tag, collect, archive or delete.
- A collection holds what you put in, or whatever a search finds.

```sh
cerebri import bookmarks.html     # from any browser, or a Karakeep export (JSON)
cerebri export ~/Desktop          # originals, saved pages, Markdown and JSON
cerebri backup /Volumes/Disk      # a copy, checked by restoring it
cerebri restore "/Volumes/Disk/Cerebri backup 2026-12-17 09-00-00"
```

## With an agent

Settings › Your subscriptions. Nothing is sent anywhere until you turn something on.

- **Codex** describes images by itself on a ChatGPT plan. Only what you save on
  purpose is sent, unless you change that.
- **Claude Code** and **Codex** can search and organize through a plugin: press
  Connect and run the command it shows. In Claude Code,
  `/loop 15m /cerebri:organize-captures` works through new captures on a Claude plan,
  and `/cerebri:find-image the orange poster from last week` finds one.
- An API key or a model on this Mac also works.

Agents get text. They see an original only after you allow it, once. Folders can be
kept from them, and Settings lists what they did.

From a terminal, while Cerebri runs:

```sh
cerebri add screenshot.png https://example.com "a note"
cerebri search '(海报 OR poster) color:orange from:2026-12-07'
cerebri get <id>
```

The search field takes the same: words, `OR`, `-without`, brackets, `"a phrase"`,
`kind:` `type:` `tag:` `app:` `color:` `from:` `to:`.

## What is where

| File | Holds |
|---|---|
| [spec/features.toml](spec/features.toml) | What Cerebri will do, in which phase |
| [spec/architecture.md](spec/architecture.md) | Data, files, jobs, text recognition, search, security |
| [spec/indexing.md](spec/indexing.md) | What happens to a saved image: stages, metadata, providers, search |
| [spec/api-v1.yaml](spec/api-v1.yaml) | The public HTTP API (OpenAPI 3.1) |
| [spec/agents.md](spec/agents.md) | Describing and finding images with an agent, and what providers allow |
| [spec/fixtures/](spec/fixtures) | Sample messages, copied into client repositories for their tests |
| [spec/unresolved.md](spec/unresolved.md) | Open questions |

`python3 scripts/check.py` checks the files above, builds the interface, and runs
the tests.

## Relation to other projects

[Oculi](https://github.com/Corporis/Oculi) is a separate app. The two share the
public API and nothing else: no code, database or process. Either runs without
the other.

Features were compared with [Karakeep](https://github.com/karakeep-app/karakeep)
at `27bf814d` (after v0.36.0). Karakeep is AGPL-3.0 and Cerebri is MIT, so only
its documentation and visible behaviour are used. No code, styles, icons, text
or database schema are copied.

## License

MIT
