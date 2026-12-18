-- Annotations from Zotero are found again by their link, so a sync brings in
-- each only once (spec/provenance.md).
CREATE INDEX items_by_document ON items (document) WHERE document IS NOT NULL;
