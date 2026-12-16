# Unresolved

- **Claude subscription in ClaudeCodeCliAdapter.** Ask Anthropic whether an
  open-source app may start the user's own signed-in Claude Code
  (spec/indexing.md). Off in published versions until then.
- **Which captures go to a model.** Saved on purpose only, by default. Needs the
  owner's yes, because automatic saving is on.
- **Karakeep's source.** The brief asks to review its schema and workers. Cerebri
  is MIT and Karakeep AGPL-3.0, so only documentation and behaviour are used, as
  decided on 2026-12-16.
- **Scheduled tasks, tried for real.** Not yet tested: whether a scheduled run in
  either app can use a local MCP server without asking each time, and Codex's
  shortest interval. This is the first thing to prove in phase C.
- **Where the ChatGPT token is kept.** OpenAI's guide shows a file readable only
  by the user. Cerebri plans to use Keychain; confirm that nothing requires a file.
- **Sign in with ChatGPT is a preview.** If it changes, API keys and local models
  still work.
- **Real captures.** Text recognition has been tried on drawn samples only.
- **Port.** 4690 is a placeholder.
- **Pages behind a proxy.** Fetching ignores the system proxy for safety, so a site
  that is reachable only through one is saved without its text. A setting that
  names a trusted proxy is the likely answer.
- **Logo on dark.** The logo has transparent parts that show the background.
  It is used unchanged until the owner decides.
- **Repository.** Public or private on GitHub is not decided.
