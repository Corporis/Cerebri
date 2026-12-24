-- The window and the application an item was saved from can be searched: often
-- the only words about a figure. The index is made again when it is opened.
DROP TABLE search;
CREATE VIRTUAL TABLE search USING fts5 (
  title, note, tags, body, text_in_image, url, file_name, ai, source,
  content = '', contentless_delete = 1,
  tokenize = "unicode61 remove_diacritics 0"
);
