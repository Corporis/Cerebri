# Cerebri

**Oculi captures. Cerebri remembers.**

Cerebri is a local-first place for screenshots, images, web pages, PDFs and
notes. It reads the text in your images on your Mac, and lets an agent you
choose describe images and find them again from a sentence.

> Status: early. Saving images, links and text, reading text in images, and
> search work on macOS. Agents, the link with Oculi and the desktop app do not
> exist yet.

## Try it

Needs macOS, Rust and Node.

```sh
(cd web && npm ci && npm run build)
cargo build --release
./target/release/cerebri          # runs until Ctrl+C
./target/release/cerebri open     # in a second terminal: opens it signed in
```

Files go to `~/Pictures/Cerebri`, the database to
`~/Library/Application Support/Cerebri`. Other apps connect with a token from
Settings.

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
