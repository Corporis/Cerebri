-- Decided on 2026-12-18: an item keeps where it came from and nothing more.
-- Cerebri no longer works out papers; what a client knows of them goes in
-- `extra` (spec/provenance.md).
DROP INDEX provenances_by_work;
DROP TABLE provenances;
DROP TABLE works;
DELETE FROM jobs WHERE stage IN ('source', 'details');
-- JSON object: whatever else the client knows of the source, for agents.
ALTER TABLE items ADD COLUMN extra TEXT;
CREATE INDEX items_by_zotero_annotation
  ON items (json_extract(extra, '$.zotero.annotation.key'))
  WHERE client = 'zotero';
