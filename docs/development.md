# Developing Cerebri

## What is where

| File | Holds |
|---|---|
| [spec/features.toml](../spec/features.toml) | What Cerebri will do, in which phase |
| [spec/architecture.md](../spec/architecture.md) | Data, files, jobs, text recognition, search, security |
| [spec/indexing.md](../spec/indexing.md) | What happens to a saved image: stages, metadata, providers, search |
| [spec/api-v1.yaml](../spec/api-v1.yaml) | The public HTTP API (OpenAPI 3.1) |
| [spec/agents.md](../spec/agents.md) | Describing and finding images with an agent, and what providers allow |
| [spec/fixtures/](../spec/fixtures) | Sample messages, copied into client repositories for their tests |
| [spec/unresolved.md](../spec/unresolved.md) | Open questions |

`python3 scripts/check.py` checks the files above, builds the interface, and runs
the tests.

## Pictures

The README's pictures come from the running service over sample files:
`python3 scripts/readme_media.py` (needs Pillow and Google Chrome). It makes a
chart, a terminal, a whiteboard, a PDF and a note, starts `cerebri` on a free
port with a library and data folder in a temporary place, adds them with
`cerebri add` so that their text is really read, and takes each view with
headless Chrome through a sign-in link that lands on it:
`http://127.0.0.1:<port>/#key=<key>&to=/library?q=chains`. An agent can open
the interface the same way. Your own library, data and browser profile are
never touched.
