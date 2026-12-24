# Cerebri

Local-first place for captures, images, links and notes. MIT. Behaviour is
compared with Karakeep (AGPL-3.0: documentation and visible behaviour only,
never copy its code, styles, icons, text or schema). Look follows the Figma file
"Cerebri-draft"; interface text is English.

## Layout
- `crates/cerebri-core`: saving, files, jobs, search, access. No HTTP server.
- `crates/cerebri-ocr`: Apple Vision, PDFKit and ImageIO. The only crate with `unsafe`.
- `crates/cerebri-models`: Codex, Claude Code, APIs and local models behind one trait.
- `crates/cerebri-server`: the `cerebri` program, `/api/v1` (public) and `/app` (own interface).
- `skills`: what an agent can do with the tools of `cerebri mcp`; the person copies them.
- `app/`: the Mac app (GPUI windows, Wry child views and React): window, menu bar, and the service inside. `scripts/bundle.sh` makes it.
- `web/`: the interface, built into the program from `web/dist`.
- `spec/`: what it should do. Change it together with the code.

## Rules
- `python3 scripts/check.py` passes before every commit (`git config core.hooksPath .githooks`).
- Originals are never changed. Agent output never overwrites what the user wrote.
- Try things with `--library` and `--data` in a temporary folder, never in the user's own.
- No dependency on Oculi in either direction; only `spec/api-v1.yaml` is shared.
- No empty crates; a crate appears when it has work.
- Commit to `dev`; ask before pushing or creating the GitHub repo.
