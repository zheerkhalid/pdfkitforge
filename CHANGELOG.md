# Changelog

## 1.1.0 (2026-12-23)

### Added

- **Forms stay fillable** after merging, extracting pages and splitting. Before, the fields looked right but could no longer be filled in. Fields with the same name in different files stay separate.
- A **Stop** button for long tasks: text recognition, saving pictures, batch, printing and Office conversion.
- **Earlier digital signatures stay valid** when you comment on, fill in or sign a signed file again: changes are added at the end instead of rewriting the file. Tools that must rewrite it (compress, redact, properties and so on) now say that the signatures are no longer valid.

### Fixed: lost or overwritten work

- Text being typed into a form field was lost when you saved, printed, closed, switched tabs or clicked the next field quickly.
- Closing the window right after a change could close without asking to save. After cancelling the "Save changes?" question, or when saving failed, the next try to close could also throw changes away.
- Saving pages as pictures and splitting replaced files of the same name in the chosen folder. They now get a free name.
- Saving over a file that is open in another tab is refused; that tab could later write its old content back.
- Areas marked for redaction kept their page number when pages were moved, deleted or undone, so the wrong content could be removed. The marks are now cleared, with a message. Saving with marks that are not applied yet warns you, and the marks stay if a redaction fails.
- A page range with spaces, such as "1 - 3", meant every page. It now means 1 to 3.
- "Remove hidden information" removed the names of form fields, which broke the form. It also missed JavaScript stored as a separate object and files attached to a spot on a page.
- A damaged settings file is kept as `settings.json.damaged` instead of being silently replaced (saved signatures are in it).
- Opening a file from Explorer while a dialog was open made the dialog work on the new document.
- Converting PowerPoint files could close a PowerPoint that was already open.

### Fixed: other

- Enter now works in the password and "Mark text" dialogs.
- Opening several protected files at once asks for each password.
- Files reopen at the page you left; this never worked.
- Duplicating pages works in password-protected files.
- Changing the text of a comment box also changes what is drawn on the page.
- Splitting by file size is much faster for long files.
- Tools that drop the password from a protected file now say so.
- Undo works across setting or removing a password.
- A crash inside a background task no longer leaves the window waiting forever.
- LibreOffice conversion stops after two minutes if it hangs.
- Pictures with a mirrored orientation are turned the right way.
- Starting PDFKitForge again brings the open window to the front, and files given with a relative path open correctly.
- The two libraries that shape and draw added text are no longer maintained; they are replaced by their maintained successors (harfrust, skrifa). The drawn text is the same.

## 1.0.2 (2026-12-19)

### Security

- Updated dependencies: security fixes. lopdf 0.36 → 0.48 (RUSTSEC-2026-0187: deeply nested PDF objects could overflow the stack; PDFKitForge already refused such files before handing them to lopdf, and now lopdf limits the depth itself too) and serde_json 1.0.157 (RUSTSEC-2026-0649, -0650, -0659). Yanked serde and owned_ttf_parser versions replaced.

### Changed

- Code tidied for the current Rust linter (clippy); no change in behaviour.

## 1.0.1 (2026-12-06)

### Security (redaction)

- **Drawings under a redaction mark are now cut out, not just covered.** Text drawn as outlines (such as text added with "Add text"), lines, shapes and backgrounds that were only partly inside a mark used to stay whole in the file under the box, and without a box the words stayed visible (the "one days" tail in the compare demo). They are now rebuilt without the part inside the mark: filled shapes are cut exactly at its edge, lines where their stroke would reach into it, and clipping is kept.
- **Every character whose glyph touches a mark is removed**, not only those with their centre inside or mostly covered.
- **Content of form XObjects** (common in PDFs printed from browsers and in merged pages) is now really removed: PDFium does not write changes inside a form back, so the old text stayed in the file. Forms touching a mark are opened up onto the page first (same position and clipping), then cut like other content.
- **Images with transparency**: soft masks, stencil masks and colour keys are rebuilt with the redacted area opaque, so a shape stored in the mask cannot be recovered, and the rest of the picture keeps its transparency (before, the whole picture turned opaque). Without boxes, redacted pixels are white instead of black.
- **Form fields, links and comments**: deleting a field's widget used to leave the field and its value in the form; fields, pop-ups and replies that pointed at deleted annotations are now removed or cleared too.
- **Redact by search** also replaces the text in document properties, XMP metadata, bookmarks, comments and other strings, and deletes comments and links that mention it.
- Replacement texts (`ActualText`, `Alt`) of marked content that was removed, and those of the matching structure elements, are removed as well. Page thumbnails and private application data (`PieceInfo`) are dropped from redacted files.

### Security (other)

- Signature check: the part of the file left out of a signature's byte range must be exactly the signature value; a forged byte range that skipped other content could be reported as intact.
- Protecting with only an open password and some restrictions now gets a random owner password; before, the open password was also the owner password, which lifted every restriction for anyone who could open the file.
- Only web and e-mail links can be opened from a document, and only after confirming.

### Fixed

- Saving (also from the command line and batch, and text export) writes a temporary file in the same folder, flushes it to disk and only then replaces the original.
- Compression never returns a file that does not open or has lost pages; the original is kept instead.
- Merge, extract and split keep bookmarks (nested) and links between the copied pages; links to pages left out are removed.
- Kurdish and Arabic text added to pages (and OCR text) can be copied and searched in other readers: the ToUnicode map gives back the typed letters, and the font is embedded once per document instead of once per text.
- Long documents: the text of pages far from the view is released while scrolling and while searching, so a 2000-page file no longer keeps hundreds of megabytes.

## 1.0.0 (2026-12-06)

First release.

- **Viewer:** tabs, thumbnails, bookmarks, search with Kurdish and Arabic letter variants, zoom and fit, continuous or single pages, two pages side by side, night mode, full-screen presentation, recent files that reopen at the last page, links, command line and Explorer right-click entries.
- **Organise:** merge PDFs and pictures (page ranges, bookmarks), split (every N pages, ranges, bookmarks, file size, single pages), drag-and-drop reordering, rotate, delete, duplicate, extract, insert blank pages and other files, pictures to PDF, pages per sheet.
- **Comment:** highlight, underline, strike-out, notes, pen, rectangles, ellipses, lines, arrows, comment boxes, stamps; move, edit and delete them; a comments list.
- **Edit:** add text in any language, add pictures, white-out, crop and trim margins, watermarks, headers, footers, page numbers and Bates numbers, document properties.
- **Forms and signatures:** fill in and flatten forms, copy form values; drawn, typed or picture signatures; PAdES digital signatures with Windows or `.pfx` certificates and a signature check.
- **Protect:** true redaction (by area or by search) with a check afterwards, AES-256 passwords and permissions, password removal, hidden-information removal.
- **Convert:** compress with a size preview, PDF to PNG or JPEG, PDF to text, Office to PDF when Office or LibreOffice is installed, OCR with Windows text recognition.
- **Compare** two PDFs (word changes and page overlay), **batch** tasks for many files, **printing** with page ranges.
- Command line: `--merge`, `--compress`, `--text`, `--info`, `--demo`, `--selftest`.
- Installer (per user) with an optional Explorer menu and an optional "Open with" entry for PDFs; portable ZIP.
