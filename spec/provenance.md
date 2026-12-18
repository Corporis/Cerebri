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
Hepatis keeps and pastes back. When something is pasted into Cerebri, the page
asks the service, which runs on the same Mac, what the pasteboard says
(`/app/pasteboard-source`): that type, else Chromium's source address. The page
puts it in the new item's source, where it is checked like any client's (R1).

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
  The Papers view lists works with their items, and copies a work as CSL JSON;
  an export puts every work in `library.json` as CSL JSON.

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
   the address itself. A work that has a DOI and no title gets title, authors and
   year from Crossref's public API, once, by a `details` stage; Crossref sees the
   DOI and nothing else. Searching Crossref by title would be a guess and belongs
   to step 4. A saved link is read once,
   by its `page` stage. A capture with an address gets a `source` stage, which
   uses the address alone if it names a work, else fetches the page once, through
   the same public-only fetcher and without keeping it. A page that cannot be
   read, or names no work, leaves the capture as the client saw it. Works are
   matched by DOI, then arXiv id; an identifier another work already has stays
   with that work. An address Zotero gave gets no `source` stage: Zotero already
   said what it is, and a conclusion that is `synced` or confirmed is never
   replaced. arXiv's DOIs (`10.48550/arXiv.<id>`) also give the arXiv id.
2. **File.** A `zotero://` link names its item. A `file://` path is looked up
   among Zotero's attachments, then by the PDF's own DOI.
3. **Page.** If the client sent none, the item's recognised text is matched
   against the pages of the known file.
4. **Inside the file.** A PNG saved by Oculi carries its source in an iTXt
   chunk named `dev.corporis.source`. When an image arrives with no source of
   its own, that one is taken, if it passes the same checks.
5. **Nothing at all (R3).** Recognised text and title are matched against the
   user's own library first, then public databases. The answers are suggestions,
   at most `guessed`, until confirmed. Best effort; not every old capture will find
   its source.

Each step is a job (architecture.md), and a repeat replaces only its own result.

## Opening the original (R6)

| Source | Opens |
|---|---|
| web page with words | the address with a text fragment (`#:~:text=`) |
| Zotero attachment | `zotero://open-pdf/library/items/<key>?page=<n>` (Zotero counts from 1) |
| other PDF | the file, in the reader the user chose; `open` cannot name a page |
| nothing better | the address |

Open Original asks the service to open the link, which opens only web
addresses, Zotero links and PDF files: a file named by a client could be an app
or a script.

## Zotero (R2)

Annotations made in Zotero come in as `synced`. Cerebri is not a reader and keeps
no library of its own; the reading happens in Zotero.

- **How.** Through Zotero's local API only (`127.0.0.1:23119`), which needs Zotero
  open with "allow other applications on this computer to communicate with Zotero"
  on. `zotero.sqlite` is never opened. While Zotero is closed nothing is read, and
  Settings says so; the next sync catches up.
- **When.** Off until the user turns it on in Settings; then every ten minutes.
  Sync Now brings annotations in once, whether it is on or not: the user asked.
  One sync at a time. Only Zotero's own address is reached: no proxy, no
  redirect, and only Zotero's eight-character keys go into a request.
- **What.** Every highlight, underline and note with words, from the user's own
  library, becomes a text item: the words as its text, the comment as its note,
  Zotero's tags as tags, `zotero://open-pdf/...?annotation=<key>` as its document,
  the page and the words as its source. Its work is the publication above the PDF,
  by DOI, arXiv id (from Archive ID, Extra, the address, or an arXiv DOI) or
  Zotero key, with title, authors and year. A PDF with nothing above it gives no
  work. An annotation that a stopped sync left without its paper gets it at the
  next sync.
- **Once.** An annotation is found again by its link, so it comes in once, and one
  the user put in the trash does not come back. One that changes or goes away in
  Zotero stays here as it came.
- **Left out.** Drawings and areas, which have no words, and group libraries
  (unresolved.md).
