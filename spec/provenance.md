# Where things come from

**Clients say what they saw; Cerebri works out what it means.** Every item should
lead back to where it came from, down to the DOI and page for a paper, and open
there again. A source that was inferred is never shown as one that was seen.

Brief: the provenance requirements of 2026-12-18. Its R1 to R6 are named below.

## Who does what

What surrounded a capture exists only at that moment: the window in front, the
tab it showed, the types on the pasteboard. So the client records it then, and
Cerebri reasons about it later, when the network and the user's library are
at hand.

| Part | Records | Never |
|---|---|---|
| Oculi (screenshots) | app and title of the window under the selection; a browser's address through its scripting, only if that tab is the window captured; a reader's file through accessibility; the page where the reader's scripting gives it | looks anything up, guesses |
| Hepatis (clipboard history) | the source the copying app put on the pasteboard: Chromium's source URL, a Safari web archive's main address, `org.nspasteboard.source` | the same |
| Browser extension (EXT-001) | address, the page's own metadata, the words taken with their surroundings | the same |
| Zotero | item, attachment, page and place of each annotation | – |
| Cerebri | everything below | changes what a client sent |

Oculi and Hepatis share nothing with Cerebri but `api-v1.yaml`. The shape they
record is `NewSource`; on the pasteboard it travels as the type
`dev.corporis.source` holding one `NewSource` as JSON, which Oculi writes,
Hepatis keeps and pastes back, and the Mac app reads when something is pasted
into it (R1).

All of it is sent only once the user turned it on in the client.

## Three records

- **Source**: what the client sent, with `observed_by` for each field. Kept as it
  came, like an original.
- **Provenance**: Cerebri's conclusion: work, place, level, what reached it,
  whether the user confirmed it. Stored apart from the source; a new conclusion
  replaces the old, and the source stays.
- **Work**: one publication, by DOI, else arXiv id, else Zotero key. Items of the
  same paper share it, so they can be browsed and exported together (R4).
  Cerebri gives standard metadata; formatting citations is for other programs.

## Levels (R5)

| Level | Means | Shown as |
|---|---|---|
| `captured` | the client saw it at capture: `pasteboard`, `app_script`, `accessibility`, `extension` | settled |
| `synced` | Zotero said so | settled |
| `matched` | Cerebri found it from something seen, such as the DOI in a saved page's metadata, or the page from a known file's text | settled, with what reached it |
| `guessed` | from the content alone (R3) | a suggestion until the user confirms it |

`window_list` alone (an app and a window title) reaches at most `matched`: a title
is a hint, not an address.

## Working it out

1. **Address.** The page's own metadata first: `citation_doi`,
   `citation_arxiv_id`, Dublin Core and Highwire tags, then a DOI or arXiv id in
   the address itself. Only if none, Crossref by title. A saved link is read once,
   by its `page` stage. A capture with an address gets a `source` stage, which
   uses the address alone if it names a work, else fetches the page once, through
   the same public-only fetcher and without keeping it. A page that cannot be
   read, or names no work, leaves the capture as the client saw it. Works are
   matched by DOI, then arXiv id; an identifier another work already has stays
   with that work.
2. **File.** A `zotero://` link names its item. A `file://` path is looked up
   among Zotero's attachments, then by the PDF's own DOI.
3. **Page.** If the client sent none, the item's recognised text is matched
   against the pages of the known file.
4. **Nothing at all (R3).** Recognised text and title are matched against the
   user's own library first, then public databases. The answers are suggestions,
   at most `guessed`, until confirmed. Best effort; not every old capture will find
   its source.

Each step is a job (architecture.md), and a repeat replaces only its own result.

## Opening the original (R6)

| Source | Opens |
|---|---|
| web page with words | the address with a text fragment (`#:~:text=`) |
| Zotero attachment | `zotero://open-pdf/library/items/<key>?page=<n>` (Zotero counts from 1) |
| other PDF | the file at the page, in the reader the user chose |
| nothing better | the address, or the file |

## Zotero (R2)

Annotations and area images made in Zotero come in with item, page and place,
as `synced`. Cerebri is not a reader and keeps no library of its own; the reading
happens in Zotero. Cerebri reads it through Zotero's local API only, which needs
Zotero running with "allow other apps" on; while it is closed, the next sync
catches up. `zotero.sqlite` is never opened.
