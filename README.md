# Cerebri

**Oculi captures. Cerebri remembers.**

Cerebri is a local-first place for screenshots, images, web pages, PDFs and
notes. It reads the text in your images on your Mac, and lets an agent you
choose describe images and find them again from a sentence.

> Status: early. Saving images, links and text, reading text in images, and
> search work on macOS, and so do agents and the link with Oculi.

## Try it

Needs macOS, Rust and Node.

```sh
scripts/bundle.sh                 # makes build/Cerebri.app; drag it to Applications
```

Closing the window leaves Cerebri in the menu bar, so that captures still arrive.
To run it in a browser instead:

```sh
(cd web && npm ci && npm run build)
cargo build --release
./target/release/cerebri          # runs until Ctrl+C
./target/release/cerebri open     # in a second terminal: opens it signed in
```

Files go to `~/Pictures/Cerebri`, the database to
`~/Library/Application Support/Cerebri`. Other apps connect with a token from
Settings.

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
