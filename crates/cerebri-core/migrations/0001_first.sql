-- Text in user columns is the user's. Text in pages and text_layers was found
-- by a job and can be made again. The two are never mixed.
CREATE TABLE items (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  title TEXT,
  note TEXT,
  body TEXT,
  url TEXT,
  captured_at TEXT NOT NULL,
  captured_ms INTEGER NOT NULL,
  day TEXT NOT NULL,
  saved_at TEXT NOT NULL,
  saved_ms INTEGER NOT NULL,
  client TEXT NOT NULL,
  intent TEXT NOT NULL,
  application TEXT,
  window_title TEXT,
  device TEXT,
  trashed_at TEXT
);
CREATE INDEX items_by_time ON items (captured_ms DESC, id DESC);
CREATE INDEX items_by_day ON items (day);

-- path is relative to the library folder.
CREATE TABLE originals (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  path_before_trash TEXT,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  media_type TEXT NOT NULL,
  width INTEGER,
  height INTEGER,
  phash INTEGER
);
CREATE INDEX originals_by_hash ON originals (sha256);

CREATE TABLE colors (
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  hex TEXT NOT NULL,
  share REAL NOT NULL,
  l REAL NOT NULL,
  a REAL NOT NULL,
  b REAL NOT NULL
);
CREATE INDEX colors_by_item ON colors (item_id);

CREATE TABLE text_layers (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  engine TEXT NOT NULL,
  engine_version TEXT NOT NULL,
  languages TEXT NOT NULL,
  text TEXT NOT NULL,
  lines TEXT NOT NULL
);

CREATE TABLE pages (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  final_url TEXT NOT NULL,
  title TEXT,
  description TEXT,
  site TEXT,
  text TEXT NOT NULL
);

CREATE TABLE tags (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE COLLATE NOCASE
);
CREATE TABLE item_tags (
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
  PRIMARY KEY (item_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX item_tags_by_tag ON item_tags (tag_id);

CREATE TABLE jobs (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  stage TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'waiting',
  attempts INTEGER NOT NULL DEFAULT 0,
  next_try_ms INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  updated_ms INTEGER NOT NULL,
  UNIQUE (item_id, stage)
);
CREATE INDEX jobs_by_state ON jobs (state, next_try_ms);

CREATE TABLE tokens (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  scopes TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL,
  last_used_at TEXT,
  revoked_at TEXT
);
CREATE TABLE sessions (
  hash TEXT PRIMARY KEY,
  created_ms INTEGER NOT NULL
) WITHOUT ROWID;

-- One row for each thing a client asked to save, so that a repeat is noticed.
CREATE TABLE requests (
  token_id INTEGER NOT NULL REFERENCES tokens (id),
  key TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  PRIMARY KEY (token_id, key)
) WITHOUT ROWID;

-- Holds prepared text only (text.rs) and can be rebuilt at any time.
CREATE VIRTUAL TABLE search USING fts5 (
  title, note, tags, body, text_in_image, url, file_name,
  content = '', contentless_delete = 1,
  tokenize = "unicode61 remove_diacritics 0"
);
