# Where things come from

**Each item says where it came from, as the client saw it, and opens it again.**
Cerebri keeps the source as it came and does not work out what it was: no
papers, no DOIs of its own. Agents read the page or the file themselves.

Decided on 2026-12-18, against the first reading of the brief (the provenance
requirements of that day), which asked for papers, DOIs and levels of trust.

## Who records what

What surrounded a capture exists only at that moment: the window in front, the
tab it showed, the types on the pasteboard. So the client records it then.

| Part | Records |
|---|---|
| Oculi (screenshots) | app and title of the window under the selection; a browser's address through its scripting, only if that tab is the window captured; a reader's file and page through its scripting |
| Hepatis (clipboard history) | the source the copying app put on the pasteboard: Chromium's source URL, a Safari web archive's main address |
| Browser extension (EXT-001) | the address and the words taken with their surroundings |
| Zotero | the PDF on disk, the page and the words; everything else Zotero knows in `extra` |

Oculi and Hepatis share nothing with Cerebri but `api-v1.yaml`. The shape they
record is `NewSource`; on the pasteboard it travels as the type
`dev.corporis.source` holding one `NewSource` as JSON, which Oculi writes and
Hepatis keeps and pastes back. When something is pasted into Cerebri, the page
asks the service, which runs on the same Mac, what the pasteboard says
(`/app/pasteboard-source`): that type, else Chromium's source address. A source
that would not pass the checks below is left out, and the paste still happens.

Clients record it unless the user turned it off (Oculi: on by default, as the owner decided on 2026-12-18).

## What is kept

The source, in the item's own row, never changed: address, file (`file://` or
`zotero://`), page counted from 0, the words with up to 60 characters on either
side, `observed_by` for each field, and `extra`. `extra` is an object of up to
200 KB with whatever else the client knows, such as Zotero's fields for the
paper; Cerebri does not read it, shows none of it, and gives it to agents and
exports as it came.

An image that arrives with no source of its own takes the one Oculi wrote into
the PNG (an iTXt chunk named `dev.corporis.source`), if it passes the same checks.

## Showing it and going back

An item's Source shows the page's host or the file's name, and the page. Open
Original opens:

| Source | Opens |
|---|---|
| a file | the file, in the reader the user chose; `open` cannot name a page |
| a page with words | the address with a text fragment (`#:~:text=`) |
| a page | the address |

The service opens only web addresses, Zotero links and PDF files: a file named
by a client could be an app or a script.

## Zotero

Annotations made in Zotero come in as text items. Cerebri is not a reader and
keeps no library of its own; the reading happens in Zotero.

- **How.** Through Zotero's local API only (`127.0.0.1:23119`), which needs Zotero
  open with "allow other applications on this computer to communicate with Zotero"
  on. `zotero.sqlite` is never opened. Only Zotero's own address is reached: no
  proxy, no redirect, and only Zotero's eight-character keys go into a request.
  While Zotero is closed nothing is read, and Settings says so.
- **When.** Off until the user turns it on in Settings; then every ten minutes.
  Sync Now brings annotations in once, whether it is on or not: the user asked.
  One sync at a time.
- **What.** Every highlight, underline and note with words, from the user's own
  library: the words as its text, the comment as its note, Zotero's tags as tags.
  Its source is the PDF on disk (the attachment's file, as the local API gives
  it) and the page; the paper's web address if it has one; and in `extra.zotero`
  the annotation, the attachment and the paper above it, as Zotero gave them.
- **Once.** An annotation is found again by its key in `extra`, so it comes in
  once, and one the user put in the trash does not come back. One that changes
  or goes away in Zotero stays here as it came.
- **Left out.** Drawings and areas, which have no words, and group libraries
  (unresolved.md).
