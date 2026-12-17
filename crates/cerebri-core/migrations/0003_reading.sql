-- Out of the library view, still found by a search.
ALTER TABLE items ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;

-- The text of a PDF or another file, and the pages of a PDF.
CREATE TABLE documents (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  title TEXT,
  pages INTEGER,
  text TEXT NOT NULL
);
CREATE TABLE sheets (
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  number INTEGER NOT NULL,
  width REAL NOT NULL,
  height REAL NOT NULL,
  lines TEXT NOT NULL,
  PRIMARY KEY (item_id, number)
) WITHOUT ROWID;

-- A page as one file, in snapshots/. It cannot be made again once the page is
-- gone, so it is backed up like an original.
CREATE TABLE snapshots (
  item_id INTEGER PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  saved_at TEXT NOT NULL,
  -- Sent by the user, so never fetched again.
  given INTEGER NOT NULL
);

-- Found again by the words themselves and those around them.
CREATE TABLE highlights (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  color TEXT NOT NULL,
  quote TEXT NOT NULL,
  before TEXT NOT NULL,
  after TEXT NOT NULL,
  -- Where it was, to choose between equal places.
  start INTEGER NOT NULL,
  page INTEGER,
  note TEXT,
  created_at TEXT NOT NULL
);
CREATE INDEX highlights_by_item ON highlights (item_id);

-- With a query it is smart and has no rows in collection_items.
CREATE TABLE collections (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  query TEXT
);
CREATE TABLE collection_items (
  collection_id INTEGER NOT NULL REFERENCES collections (id) ON DELETE CASCADE,
  item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  PRIMARY KEY (collection_id, item_id)
) WITHOUT ROWID;
CREATE INDEX collections_by_item ON collection_items (item_id);

-- Pages saved before snapshots were kept get one now.
INSERT INTO jobs (item_id, stage, updated_ms)
SELECT id, 'snapshot', saved_ms FROM items WHERE kind = 'link' AND trashed_at IS NULL;
