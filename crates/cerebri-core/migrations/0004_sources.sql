-- What a client saw at capture, beside application and window_title, and how
-- it saw each part. Kept as it came, like an original (spec/provenance.md).
ALTER TABLE items ADD COLUMN document TEXT;
-- Of document, counted from 0.
ALTER TABLE items ADD COLUMN page INTEGER;
-- JSON: {exact, prefix, suffix}.
ALTER TABLE items ADD COLUMN anchor TEXT;
-- JSON: field name to how it was seen.
ALTER TABLE items ADD COLUMN observed_by TEXT;

-- One publication. Items of the same paper share it.
CREATE TABLE works (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  doi TEXT UNIQUE,
  arxiv TEXT UNIQUE,
  zotero_key TEXT UNIQUE,
  title TEXT,
  -- JSON list of names.
  authors TEXT NOT NULL DEFAULT '[]',
  year INTEGER
);

-- Cerebri's conclusion about where an item came from. A new one replaces the
-- old; the source in items stays.
CREATE TABLE provenances (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  level TEXT NOT NULL,
  by TEXT NOT NULL,
  confirmed INTEGER NOT NULL DEFAULT 0,
  work_id INTEGER REFERENCES works (id),
  url TEXT,
  document TEXT,
  page INTEGER,
  anchor TEXT,
  updated_at TEXT NOT NULL
);
CREATE INDEX provenances_by_work ON provenances (work_id);
