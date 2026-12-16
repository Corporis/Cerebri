-- What a model said, apart from everything the user wrote.
CREATE TABLE ai_results (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  provider TEXT NOT NULL,
  model TEXT,
  created_at TEXT NOT NULL,
  prompt_version INTEGER NOT NULL,
  result TEXT NOT NULL,
  title TEXT,
  caption TEXT,
  content_type TEXT,
  -- Every word in the result, for the index.
  words TEXT NOT NULL,
  -- Suggestions the user does not want, as JSON: ["title", "tag:…"].
  dismissed TEXT NOT NULL DEFAULT '[]'
);

-- Kept from agents and models.
ALTER TABLE items ADD COLUMN private INTEGER NOT NULL DEFAULT 0;
CREATE TABLE private_folders (path TEXT PRIMARY KEY) WITHOUT ROWID;

-- by_user: asked for this very item, so its image may be sent.
ALTER TABLE jobs ADD COLUMN by_user INTEGER NOT NULL DEFAULT 0;
ALTER TABLE jobs ADD COLUMN claim TEXT;
ALTER TABLE jobs ADD COLUMN claim_token INTEGER;
ALTER TABLE jobs ADD COLUMN claim_until_ms INTEGER;
ALTER TABLE jobs ADD COLUMN claims INTEGER NOT NULL DEFAULT 0;

CREATE TABLE approvals (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  token_id INTEGER NOT NULL REFERENCES tokens (id),
  reason TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  expires_ms INTEGER NOT NULL
);

CREATE TABLE access_log (
  id INTEGER PRIMARY KEY,
  at TEXT NOT NULL,
  who TEXT NOT NULL,
  action TEXT NOT NULL,
  detail TEXT NOT NULL,
  found INTEGER
);

CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE usage (
  month TEXT PRIMARY KEY,
  calls INTEGER NOT NULL DEFAULT 0,
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

-- Filled again when the library opens (lib.rs).
DROP TABLE search;
CREATE VIRTUAL TABLE search USING fts5 (
  title, note, tags, body, text_in_image, url, file_name, ai,
  content = '', contentless_delete = 1,
  tokenize = "unicode61 remove_diacritics 0"
);
