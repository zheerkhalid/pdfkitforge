<div align="center">

<img src="docs/assets/pdfkitforge-icon.png" alt="PDFKitForge logo" width="128" height="128" />

# PDFKitForge

### Every everyday PDF job in one small Windows app, offline.

A PDF viewer and toolkit for Windows, written in **Rust**.
Read, search, comment, fill in, sign, merge, split, reorder, compress, protect, redact, convert and OCR PDF files without uploading them anywhere and without an account. Kurdish and Arabic text is shown, searched and typed properly.

<p>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-B7410E?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-F5A623?style=for-the-badge" />
  <img alt="EXE size" src="https://img.shields.io/badge/EXE-15.4%20MB-E63946?style=for-the-badge" />
</p>

<p>
  <img alt="Engine" src="https://img.shields.io/badge/engine-PDFium-1D3557?style=flat-square" />
  <img alt="Redaction" src="https://img.shields.io/badge/redaction-really%20removes%20content-2BD9A0?style=flat-square" />
  <img alt="Signatures" src="https://img.shields.io/badge/digital%20signatures-PAdES-2BD9A0?style=flat-square" />
  <img alt="Encryption" src="https://img.shields.io/badge/encryption-AES--256-2BD9A0?style=flat-square" />
  <img alt="No telemetry" src="https://img.shields.io/badge/telemetry-none-2BD9A0?style=flat-square" />
  <img alt="Tests" src="https://img.shields.io/badge/tests-95%20passing-2BD9A0?style=flat-square" />
  <img alt="Made by Zheer Khalid" src="https://img.shields.io/badge/made%20by-Zheer%20Khalid-E63946?style=flat-square" />
</p>

[**Features**](#-features) ·
[**Screenshots**](#%EF%B8%8F-screenshots) ·
[**Download**](#-download) ·
[**Limits**](#-good-to-know) ·
[**Command line**](#%EF%B8%8F-command-line) ·
[**Developer**](#-developer)

<img src="docs/screenshots/annotate.png" alt="PDFKitForge with comments on a report" width="900" />

</div>

---

> [!NOTE]
> Everything was tested on PDFs that PDFKitForge's own tests generate (invented companies and people, English, Kurdish and Arabic text, forms, encrypted and deliberately damaged files). Digital signatures were checked with OpenSSL, encryption by reopening with the password, redaction by extracting the text again, rendering the redacted areas and scanning every decoded stream of the saved file. **Not tested yet:** printing on a real printer, the installer itself, Office conversion on a PC with Office or LibreOffice, and very large or unusual PDFs from the wild. Keep a copy of important files until you trust it.

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 📖 Read
- Tabs for several documents, page thumbnails, bookmarks
- Search with **Kurdish and Arabic letter variants** matched (ی/ي, ک/ك, ە/ه, harakat, Arabic and Persian digits)
- Fit width, fit page, any zoom; continuous or page by page; **two pages** side by side
- **Night mode** (dark pages), full-screen **presentation** (F5)
- Recent files reopen at the page you left
- Open from the command line or Explorer's right-click menu

</td>
<td width="50%" valign="top">

### 🗂️ Organise
- **Merge** PDFs and pictures, with a page range per file and optional bookmarks
- **Split** every N pages, by ranges, at bookmarks, by file size, or every page
- **Drag and drop** pages to reorder; rotate, delete, duplicate, extract
- Insert blank pages or other PDFs and pictures
- **Pictures to PDF**, and pages per sheet (2, 4, 6 or 9)

</td>
</tr>
<tr>
<td valign="top">

### 🖍️ Comment and edit
- Highlight, underline, strike out, sticky notes, freehand pen
- Rectangles, ellipses, lines, arrows, comment boxes, **stamps** (Approved, Draft, Paid, Kurdish and Arabic ones too)
- Add text (any language) and pictures, white-out, **crop** and trim margins
- **Watermarks** (text or logo), **headers, footers, page numbers and Bates numbers**
- Undo and redo for every change

</td>
<td valign="top">

### ✍️ Fill and sign
- Fill in form fields: text, check boxes, radio buttons, lists; forms **stay fillable** when merged, split or extracted
- **Flatten** forms and comments
- Your signature: **draw**, **type** (handwriting fonts) or a **picture**, saved for next time
- **Digital signatures (PAdES)** with a certificate from Windows or a `.pfx` file, visible or invisible
- **Check signatures**: intact, covers the whole file, trusted by Windows
- Comments and form entries added to a signed file **keep earlier signatures valid**

</td>
</tr>
<tr>
<td valign="top">

### 🔒 Protect and clean
- **True redaction**: marked text, pictures and drawings are removed from the file, then checked
- Mark by dragging or by searching ("every place this number appears")
- **AES-256** passwords and permissions (print, copy, change…), remove a password you know
- **Remove hidden information**: document properties, XMP, comment authors, JavaScript, attachments

</td>
<td valign="top">

### 🔄 Convert and more
- **Compress** with the new size shown before you save
- PDF to **PNG or JPEG** pages, PDF to **text**
- Word, Excel and PowerPoint to PDF, when Office or LibreOffice is installed
- **OCR** with the text recognition built into Windows: scans become searchable
- **Compare** two versions: word changes and a page overlay
- **Batch**: compress, watermark, number, convert, protect, clean or rotate many files
- **Print** with page ranges

</td>
</tr>
</table>

## 🖼️ Screenshots

<table>
<tr>
<td width="50%" align="center"><b>Home: open a file or pick a tool</b><br><img src="docs/screenshots/home.png" alt="Home" /></td>
<td width="50%" align="center"><b>Reading with bookmarks</b><br><img src="docs/screenshots/viewer.png" alt="Viewer" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Kurdish and Arabic, shaped and in order</b><br><img src="docs/screenshots/kurdish.png" alt="Kurdish document" /></td>
<td width="50%" align="center"><b>Search</b><br><img src="docs/screenshots/search.png" alt="Search" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Organise pages by drag and drop</b><br><img src="docs/screenshots/organise.png" alt="Organise pages" /></td>
<td width="50%" align="center"><b>Fill in a form and sign</b><br><img src="docs/screenshots/sign.png" alt="Fill and sign" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Redact: marked, then removed for good</b><br><img src="docs/screenshots/redact.png" alt="Redaction" /></td>
<td width="50%" align="center"><b>Compare two versions</b><br><img src="docs/screenshots/compare.png" alt="Compare" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Merge</b><br><img src="docs/screenshots/merge.png" alt="Merge" /></td>
<td width="50%" align="center"><b>Batch</b><br><img src="docs/screenshots/batch.png" alt="Batch" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Compress</b><br><img src="docs/screenshots/compress.png" alt="Compress" /></td>
<td width="50%" align="center"><b>Password and permissions</b><br><img src="docs/screenshots/security.png" alt="Security" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Header, footer and page numbers</b><br><img src="docs/screenshots/headerfooter.png" alt="Header and footer" /></td>
<td width="50%" align="center"><b>Watermark</b><br><img src="docs/screenshots/watermark.png" alt="Watermark" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Night mode</b><br><img src="docs/screenshots/night.png" alt="Night mode" /></td>
<td width="50%" align="center"><b>Light theme</b><br><img src="docs/screenshots/light-theme.png" alt="Light theme" /></td>
</tr>
</table>

<sub>Screenshots use the built-in demo mode (<code>PDFKitForge.exe --demo</code>), with invented documents, companies and people.</sub>

## 📥 Download

Get it from the [**latest release**](https://github.com/zheerkhalid/pdfkitforge/releases/latest):

| File | What it is |
|---|---|
| `PDFKitForge-Setup.exe` | Installer with shortcuts, the optional Explorer menu, an optional "Open with" entry for PDFs, and an uninstaller |
| `PDFKitForge-x.y.z-portable-x64.zip` | Portable: unzip and run |
| `PDFKitForge.exe` | The bare 15.4 MB EXE |

PDFKitForge works without administrator rights and needs nothing else installed. Settings, recent files and saved signatures are kept in `%LOCALAPPDATA%\PDFKitForge`. The installer never makes PDFKitForge your default PDF program; Windows lets you choose that yourself.

## 📌 Good to know

- **OCR** uses the languages whose Windows text-recognition pack is installed (Settings > Time & language > Language & region). Arabic has one. **Kurdish (Sorani) has none**, so Kurdish scans cannot be recognised yet; Kurdish text that is already in a PDF works everywhere else.
- **Office to PDF** needs Microsoft Office or LibreOffice. Without them, print from any program to *Microsoft Print to PDF*.
- **Editing existing text** in a PDF is not offered: you can add text, white it out or redact it, but not retype a paragraph that is already there.
- **Redaction** removes everything under the marks from the file: every character whose letter touches a mark, the parts of drawings inside it (text drawn as outlines, lines, shapes, backgrounds are cut at its edge), picture pixels (transparency masks included), and content inside form XObjects. Comments, links and form fields touching a mark are deleted with their values. Text marked by searching is also replaced in the document properties, XMP, bookmarks and comments. The file is rewritten as one clean revision (no earlier versions, thumbnails or private application data), any password is removed from that copy, and it checks afterwards that no text is left under the marks and refuses to save if it finds any. Gradient fills (shadings) only partly inside a mark are kept under the box, since they hold no detail of their own.
- **Digital signatures** are added as a signed copy. A time stamp from a time-stamp server is not added, and long-term validation data is not embedded. Checking tells you whether the file changed since signing and whether Windows trusts the certificate. Compressing, redacting, changing the properties or the password rewrites the file, which ends earlier signatures; PDFKitForge tells you.
- **Forms** stay fillable after merging, extracting and splitting, but not on pages added with *Insert file*: there the fields only keep their look.
- **White-out** only covers content; use Redact when something must really be gone.
- **Permissions** (no printing, no copying) are honoured by most programs but are not real protection; only the password to open encrypts the content.
- Printing goes through the normal Windows print dialog (page ranges, copies, any printer, including *Microsoft Print to PDF*).

## ⌨️ Command line

| Command | What it does |
|---|---|
| `PDFKitForge.exe file.pdf …` | Open files (pictures become a new PDF) |
| `PDFKitForge.exe --merge out.pdf a.pdf b.pdf photo.jpg` | Merge PDFs and pictures, with a bookmark per file |
| `PDFKitForge.exe --compress in.pdf out.pdf [light\|balanced\|strong]` | Save a smaller copy |
| `PDFKitForge.exe --text in.pdf out.txt` | Save the text of every page (UTF-8) |
| `PDFKitForge.exe --info in.pdf [--password pw]` | Pages, size, title, protection |
| `PDFKitForge.exe --register-menu` / `--unregister-menu` | Add or remove the Explorer right-click entries |
| `PDFKitForge.exe --demo` | Invented documents; nothing on your PC is read or changed |
| `PDFKitForge.exe --selftest` | Build test documents in memory and run every main feature on them, including damaged files |

## 🏗️ Build from source

Requires Rust (stable, MSVC toolchain) on Windows.

```powershell
git clone https://github.com/zheerkhalid/pdfkitforge
cd pdfkitforge
powershell -ExecutionPolicy Bypass -File scripts\fetch-pdfium.ps1   # PDFium build used by the app
cargo build --release
# -> target\release\PDFKitForge.exe
cargo test
```

`scripts\package.ps1` builds the release EXE, the portable ZIP and the installer (with Inno Setup 6); it respects `CARGO_TARGET_DIR`.

How it is made:

- **[PDFium](https://pdfium.googlesource.com/pdfium/)** (BSD-3-Clause / Apache-2.0) draws pages, extracts text, fills forms and edits page content. The library is packed into the EXE and unpacked to `%LOCALAPPDATA%\PDFKitForge\runtime` on first start.
- **[lopdf](https://crates.io/crates/lopdf)** handles the file structure: encryption (AES-256, revision 6), redaction checks, hidden-information removal, compression and incremental saves for signatures.
- Text is shaped with **harfrust** and drawn as outlines with an invisible text layer, so added Kurdish and Arabic text looks right and is still searchable.
- Signatures use the Windows CryptoAPI (CMS, detached, `ETSI.CAdES.detached`); OCR uses `Windows.Media.Ocr`; printing uses the Windows print dialog.
- The icon is drawn in code at build time; the C runtime is linked statically. Third-party licences are in [`NOTICE`](NOTICE).

## 👨‍💻 Developer

<table>
<tr>
<td align="center" width="140">
  <a href="https://zheer.dev">
    <img src="docs/assets/zheer-logo.png" alt="Zheer Khalid logo" width="110" />
  </a>
</td>
<td>

**Designed and developed by [Zheer Khalid](https://zheer.dev)**

🌐 Website: **[zheer.dev](https://zheer.dev)**  
🐙 GitHub: **[@zheerkhalid](https://github.com/zheerkhalid)**  
🧩 All the Forge apps in one place: **[ForgeDock](https://github.com/zheerkhalid/forgedock)**

If PDFKitForge is useful to you, a ⭐ on the repo is appreciated.

</td>
</tr>
</table>

## 📄 License

MIT © 2026 [Zheer Khalid](https://zheer.dev). See [`LICENSE`](LICENSE). PDFKitForge includes PDFium and other open-source components; see [`NOTICE`](NOTICE).

<div align="center">
<sub>Built with 🦀 Rust and ❤️ by <a href="https://zheer.dev">zheer.dev</a></sub>
</div>
