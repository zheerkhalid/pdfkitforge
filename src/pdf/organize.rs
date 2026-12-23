//! Merging, splitting and page changes (rotate, delete, move, extract,
//! insert, blank pages), images to PDF and pages per sheet.

use super::lowlevel;
use crate::pdfium::{Document, Rgba};
use std::path::Path;

/// A source document for merging: its bytes, a password and a label used
/// for the bookmark that marks where it starts.
pub struct Source {
    pub bytes: Vec<u8>,
    pub password: String,
    pub label: String,
    /// Pages to take (all when empty).
    pub pages: Vec<usize>,
}

/// Merges documents in order. With `bookmarks`, each file gets an outline
/// entry pointing at its first page.
pub fn merge(sources: Vec<Source>, bookmarks: bool) -> Result<Vec<u8>, String> {
    if sources.is_empty() {
        return Err("Add at least one file.".into());
    }
    let mut out = Document::new()?;
    let mut used: Vec<(Document, Vec<usize>, String)> = Vec::new();
    for s in sources {
        let src = Document::open(s.bytes, &s.password).map_err(|e| format!("{}: {e}", s.label))?;
        let pages: Vec<usize> = if s.pages.is_empty() {
            (0..src.page_count()).collect()
        } else {
            s.pages.clone()
        };
        if pages.is_empty() {
            continue;
        }
        let at = out.page_count();
        out.import_pages(&src, &pages, at)
            .map_err(|e| format!("{}: {e}", s.label))?;
        used.push((src, pages, s.label.clone()));
    }
    if out.page_count() == 0 {
        return Err("The files have no pages.".into());
    }
    let bytes = out.save(false)?;
    let parts: Vec<(&Document, &[usize], &str)> = used.iter().map(|(d, p, l)| (d, p.as_slice(), l.as_str())).collect();
    let bytes = carry_structure(bytes, &parts, bookmarks && parts.len() > 1)?;
    let forms: Vec<Option<lowlevel::FormBasics>> = used.iter().map(|(d, _, _)| form_basics(d)).collect();
    let forms: Vec<(Option<&lowlevel::FormBasics>, &[usize])> = forms.iter().zip(&used).map(|(f, u)| (f.as_ref(), u.1.as_slice())).collect();
    lowlevel::restore_forms(bytes, &forms)
}

/// What the pages of a fillable form need to stay fillable when copied.
fn form_basics(doc: &Document) -> Option<lowlevel::FormBasics> {
    if doc.form_type() == 0 {
        return None;
    }
    doc.save(true).ok().and_then(|b| lowlevel::form_basics(&b).ok().flatten())
}

/// A copy of some pages as a new document.
pub fn extract(doc: &Document, pages: &[usize]) -> Result<Vec<u8>, String> {
    extract_with(doc, pages, form_basics(doc).as_ref())
}

fn extract_with(doc: &Document, pages: &[usize], form: Option<&lowlevel::FormBasics>) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("Choose at least one page.".into());
    }
    let mut out = Document::new()?;
    out.import_pages(doc, pages, 0)?;
    let bytes = out.save(false)?;
    let bytes = carry_structure(bytes, &[(doc, pages, "")], false)?;
    lowlevel::restore_forms(bytes, &[(form, pages)])
}

/// Bookmarks of a source mapped to output pages. An entry whose page was not
/// copied is left out, its children moving up a level.
fn map_outline(items: &[crate::pdfium::Outline], map: &impl Fn(usize) -> Option<usize>) -> Vec<lowlevel::OutlineNode> {
    let mut out = Vec::new();
    for it in items {
        let kids = map_outline(&it.children, map);
        match it.page.and_then(map) {
            Some(p) => out.push(lowlevel::OutlineNode { title: it.title.clone(), page: p, y: it.y, children: kids }),
            None => out.extend(kids),
        }
    }
    out
}

/// After pages were copied (PDFium drops or breaks links to pages copied
/// later, and never copies bookmarks): points links between copied pages at
/// their new places, removes links to pages left behind, and carries the
/// bookmarks of the copied pages over. With `per_file`, each source gets a
/// bookmark of its own (its label) holding its bookmarks.
fn carry_structure(bytes: Vec<u8>, parts: &[(&Document, &[usize], &str)], per_file: bool) -> Result<Vec<u8>, String> {
    use crate::pdfium::LinkTarget;
    use std::collections::HashMap;
    // (source, source page) -> first output page.
    let mut first: HashMap<(usize, usize), usize> = HashMap::new();
    let mut origin: Vec<(usize, usize)> = Vec::new();
    for (s, (_, pages, _)) in parts.iter().enumerate() {
        for &p in pages.iter() {
            first.entry((s, p)).or_insert(origin.len());
            origin.push((s, p));
        }
    }
    let mut fixes = Vec::new();
    for (i, &(s, p)) in origin.iter().enumerate() {
        let Ok(page) = parts[s].0.page(p) else { continue };
        for l in page.links() {
            if let LinkTarget::Page(t, y) = l.target {
                fixes.push(lowlevel::LinkFix {
                    page: i,
                    rect: [l.rect.left, l.rect.bottom, l.rect.right, l.rect.top],
                    target: first.get(&(s, t)).map(|&j| (j, y)),
                });
            }
        }
    }
    let mut nodes = Vec::new();
    let mut start = 0;
    for (s, (doc, pages, label)) in parts.iter().enumerate() {
        let mapped = map_outline(&doc.outline(10_000), &|p| first.get(&(s, p)).copied());
        if per_file {
            nodes.push(lowlevel::OutlineNode { title: label.to_string(), page: start, y: None, children: mapped });
        } else {
            nodes.extend(mapped);
        }
        start += pages.len();
    }
    let bytes = if fixes.is_empty() { bytes } else { lowlevel::fix_links(&bytes, &fixes)? };
    if nodes.is_empty() {
        Ok(bytes)
    } else {
        lowlevel::write_outline(&bytes, &nodes)
    }
}

/// How to split.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitMode {
    /// A new file every N pages.
    EveryN(usize),
    /// One file per range (0-based page lists).
    Ranges(Vec<Vec<usize>>),
    /// A new file at each top-level bookmark.
    Bookmarks,
    /// Files no larger than this many bytes (as far as single pages allow).
    MaxSize(u64),
    /// Every page on its own.
    Single,
}

/// One part of a split: a name suffix ("p1-3") and its bytes.
pub struct Part {
    pub suffix: String,
    pub bytes: Vec<u8>,
    pub pages: Vec<usize>,
}

fn suffix(pages: &[usize]) -> String {
    match (pages.first(), pages.last()) {
        (Some(a), Some(b)) if a == b => format!("p{}", a + 1),
        (Some(a), Some(b)) if pages.len() == b - a + 1 => format!("p{}-{}", a + 1, b + 1),
        _ => format!("p{}", super::ranges::format(pages).replace(", ", "_")),
    }
}

/// Splits a document into parts.
pub fn split(doc: &Document, mode: &SplitMode) -> Result<Vec<Part>, String> {
    let n = doc.page_count();
    if n == 0 {
        return Err("The document has no pages.".into());
    }
    let form = form_basics(doc);
    let groups: Vec<Vec<usize>> = match mode {
        SplitMode::Single => (0..n).map(|p| vec![p]).collect(),
        SplitMode::EveryN(k) => {
            let k = (*k).max(1);
            (0..n).collect::<Vec<_>>().chunks(k).map(|c| c.to_vec()).collect()
        }
        SplitMode::Ranges(r) => r.iter().filter(|g| !g.is_empty()).cloned().collect(),
        SplitMode::Bookmarks => {
            let mut starts: Vec<usize> = doc.outline(10_000).iter().filter_map(|o| o.page).collect();
            starts.push(0);
            starts.sort_unstable();
            starts.dedup();
            if starts.len() < 2 {
                return Err("This document has no bookmarks to split at.".into());
            }
            let mut groups = Vec::new();
            for (i, &s) in starts.iter().enumerate() {
                let e = starts.get(i + 1).copied().unwrap_or(n);
                if s < e {
                    groups.push((s..e).collect());
                }
            }
            groups
        }
        SplitMode::MaxSize(limit) => {
            // Greedy: as many pages as fit. Every size that is tried costs a
            // copy, so the length is searched for in steps that double and
            // then halve, starting from what fitted last time.
            let mut groups: Vec<Vec<usize>> = Vec::new();
            let mut start = 0;
            let mut guess = 1;
            while start < n {
                let left = n - start;
                let fits = |len: usize| -> Result<bool, String> {
                    let pages: Vec<usize> = (start..start + len).collect();
                    Ok(extract_with(doc, &pages, form.as_ref())?.len() as u64 <= *limit)
                };
                // `good` pages fit (one page always stands), `bad` do not.
                let (mut good, mut bad) = (1, left + 1);
                let mut len = guess.clamp(1, left);
                while bad - good > 1 {
                    if len <= good {
                        len = good + 1;
                    } else if len >= bad {
                        len = good + (bad - good) / 2;
                    }
                    if fits(len)? {
                        good = len;
                        len = if bad > left { len.saturating_mul(2).min(left) } else { good + (bad - good) / 2 };
                    } else {
                        bad = len;
                        len = good + (bad - good) / 2;
                    }
                }
                groups.push((start..start + good).collect());
                start += good;
                guess = good;
            }
            groups
        }
    };
    if groups.is_empty() {
        return Err("Nothing to split.".into());
    }
    groups
        .into_iter()
        .map(|g| {
            Ok(Part {
                suffix: suffix(&g),
                bytes: extract_with(doc, &g, form.as_ref())?,
                pages: g,
            })
        })
        .collect()
}

/// Turns pages by quarter turns (1 = 90° clockwise, 3 = 90° anticlockwise).
pub fn rotate(doc: &Document, pages: &[usize], quarter_turns: i32) -> Result<(), String> {
    for &p in pages {
        let mut page = doc.page(p)?;
        let r = (page.rotation() as i32 + quarter_turns).rem_euclid(4) as u8;
        page.set_rotation(r);
    }
    Ok(())
}

/// Deletes pages (keeps at least one page).
pub fn delete(doc: &mut Document, pages: &[usize]) -> Result<(), String> {
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.len() >= doc.page_count() {
        return Err("A PDF needs at least one page. Delete fewer pages.".into());
    }
    for p in sorted.into_iter().rev() {
        doc.delete_page(p);
    }
    Ok(())
}

/// Sets a new page order: `order[i]` is the old index of the new page i.
pub fn reorder(doc: &mut Document, order: &[usize]) -> Result<(), String> {
    let n = doc.page_count();
    let mut check = order.to_vec();
    check.sort_unstable();
    if check != (0..n).collect::<Vec<_>>() {
        return Err("The new order must list every page once.".into());
    }
    if order.iter().enumerate().all(|(i, &p)| i == p) {
        return Ok(());
    }
    doc.move_pages(order, 0)
}

/// Copies pages within the document, inserting the copies after the last one.
pub fn duplicate(doc: &mut Document, pages: &[usize]) -> Result<(), String> {
    // Without the password: a protected copy could not be opened here.
    let bytes = doc.save(true)?;
    let copy = Document::open(bytes, "").map_err(|e| e.to_string())?;
    let at = pages.iter().max().map(|m| m + 1).unwrap_or(0);
    doc.import_pages(&copy, pages, at)
}

/// Inserts empty pages of the size of page `like` (or A4).
pub fn insert_blank(doc: &mut Document, at: usize, count: usize, like: Option<usize>) -> Result<(), String> {
    let (w, h) = like
        .and_then(|p| doc.page_size(p))
        .unwrap_or(super::A4);
    for i in 0..count.max(1) {
        doc.new_page((at + i).min(doc.page_count()), w, h)?;
    }
    Ok(())
}

/// Inserts pages of another PDF at `at`.
pub fn insert_from(doc: &mut Document, other: &Document, pages: &[usize], at: usize) -> Result<(), String> {
    let pages: Vec<usize> = if pages.is_empty() {
        (0..other.page_count()).collect()
    } else {
        pages.to_vec()
    };
    doc.import_pages(other, &pages, at.min(doc.page_count()))
}

/// Pages for images.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ImagePage {
    /// The page takes the size of each image (at 96 dpi).
    FitImage,
    A4,
    Letter,
}

/// One image to place: file bytes and its name.
pub fn images_to_pdf(files: &[std::path::PathBuf], page: ImagePage, margin: f32) -> Result<Vec<u8>, String> {
    let mut doc = Document::new()?;
    for path in files {
        add_image_page(&mut doc, path, page, margin)?;
    }
    if doc.page_count() == 0 {
        return Err("Add at least one image.".into());
    }
    doc.save(false)
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() > 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

/// Reads an image; JPEGs stay as they are (no quality loss), others are
/// decoded. EXIF orientation is applied to decoded images.
pub fn load_image(path: &Path) -> Result<(Vec<u8>, Option<Rgba>, u32, u32), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    let img = image::load_from_memory(&bytes).map_err(|e| format!("{name}: not a readable image ({e})"))?;
    let (w, h) = (img.width(), img.height());
    if is_jpeg(&bytes) && !jpeg_is_cmyk(&bytes) && jpeg_orientation(&bytes) <= 1 {
        return Ok((bytes, None, w, h));
    }
    let mut img = img;
    match jpeg_orientation(&bytes) {
        2 => img = img.fliph(),
        3 => img = img.rotate180(),
        4 => img = img.flipv(),
        5 => img = img.rotate90().fliph(),
        6 => img = img.rotate90(),
        7 => img = img.rotate270().fliph(),
        8 => img = img.rotate270(),
        _ => {}
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((
        Vec::new(),
        Some(Rgba { width: w, height: h, pixels: rgba.into_raw() }),
        w,
        h,
    ))
}

fn jpeg_is_cmyk(bytes: &[u8]) -> bool {
    // SOF marker: components count 4.
    let mut i = 2;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xFF {
            return false;
        }
        let m = bytes[i + 1];
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            return bytes.get(i + 9) == Some(&4);
        }
        i += 2 + len;
    }
    false
}

/// EXIF orientation of a JPEG (1 when absent).
fn jpeg_orientation(bytes: &[u8]) -> u16 {
    let mut i = 2;
    while i + 4 < bytes.len() {
        if bytes[i] != 0xFF {
            return 1;
        }
        let m = bytes[i + 1];
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if m == 0xE1 && bytes.get(i + 4..i + 10) == Some(b"Exif\0\0") {
            let t = &bytes[(i + 10).min(bytes.len())..(i + 2 + len).min(bytes.len())];
            if t.len() < 8 {
                return 1;
            }
            let le = &t[0..2] == b"II";
            let rd16 = |o: usize| -> u16 {
                t.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }).unwrap_or(0)
            };
            let rd32 = |o: usize| -> u32 {
                t.get(o..o + 4)
                    .map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
                    .unwrap_or(0)
            };
            let ifd = rd32(4) as usize;
            let n = rd16(ifd) as usize;
            for k in 0..n.min(64) {
                let e = ifd + 2 + k * 12;
                if rd16(e) == 0x0112 {
                    return rd16(e + 8);
                }
            }
            return 1;
        }
        if m == 0xDA {
            return 1;
        }
        i += 2 + len;
    }
    1
}

fn add_image_page(doc: &mut Document, path: &Path, page: ImagePage, margin: f32) -> Result<(), String> {
    let (jpeg, rgba, w, h) = load_image(path)?;
    // Natural size at 96 dpi, limited to a sensible page size.
    let (iw, ih) = (w as f32 * 72.0 / 96.0, h as f32 * 72.0 / 96.0);
    let (pw, ph) = match page {
        ImagePage::FitImage => {
            let k = (5000.0 / iw.max(ih)).min(1.0);
            (iw * k + 2.0 * margin, ih * k + 2.0 * margin)
        }
        ImagePage::A4 | ImagePage::Letter => {
            let (a, b) = if page == ImagePage::A4 { super::A4 } else { super::LETTER };
            // Landscape pages for landscape images.
            if w > h { (b, a) } else { (a, b) }
        }
    };
    let at = doc.page_count();
    doc.new_page(at, pw, ph)?;
    let avail_w = (pw - 2.0 * margin).max(1.0);
    let avail_h = (ph - 2.0 * margin).max(1.0);
    let k = (avail_w / iw).min(avail_h / ih);
    let k = if page == ImagePage::FitImage { k } else { k.min(avail_w / iw).min(avail_h / ih) };
    let (dw, dh) = (iw * k, ih * k);
    let (x, y) = ((pw - dw) / 2.0, (ph - dh) / 2.0);
    let mut obj = match &rgba {
        None => doc.new_jpeg_image(&jpeg)?,
        Some(img) => doc.new_image(img)?,
    };
    obj.set_matrix([dw, 0.0, 0.0, dh, x, y]);
    let mut pg = doc.page(at)?;
    pg.insert(obj);
    pg.generate_content()?;
    Ok(())
}

/// Places several pages on each sheet (2, 4, 6, 9 or 16 per sheet).
pub fn n_up(doc: &Document, per_sheet: usize, sheet: (f32, f32)) -> Result<Vec<u8>, String> {
    let (nx, ny) = match per_sheet {
        2 => (2, 1),
        4 => (2, 2),
        6 => (3, 2),
        9 => (3, 3),
        16 => (4, 4),
        _ => return Err("Choose 2, 4, 6, 9 or 16 pages per sheet.".into()),
    };
    // Two or six per sheet read best in landscape.
    let (w, h) = if nx > ny { (sheet.1, sheet.0) } else { sheet };
    let out = doc.n_up(w, h, nx, ny)?;
    out.save(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, page_text, text_pdf};
    use crate::pdfium::lock;

    fn three() -> Vec<u8> {
        text_pdf(&[&["Page one"], &["Page two"], &["Page three"]])
    }

    #[test]
    fn merge_split_extract() {
        let _g = lock();
        let a = Source { bytes: three(), password: String::new(), label: "First".into(), pages: vec![] };
        let b = Source { bytes: text_pdf(&[&["Other A"], &["Other B"]]), password: String::new(), label: "Second".into(), pages: vec![1] };
        let merged = merge(vec![a, b], true).unwrap();
        let doc = Document::open(merged, "").unwrap();
        assert_eq!(doc.page_count(), 4);
        assert!(page_text(&doc, 3).contains("Other B"));
        let outline = doc.outline(100);
        assert_eq!(outline.len(), 2);
        assert_eq!(outline[1].title, "Second");
        assert_eq!(outline[1].page, Some(3));

        let parts = split(&doc, &SplitMode::EveryN(3)).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].suffix, "p1-3");
        assert!(all_text(&parts[1].bytes).contains("Other B"));
        let parts = split(&doc, &SplitMode::Bookmarks).unwrap();
        assert_eq!(parts.iter().map(|p| p.pages.len()).collect::<Vec<_>>(), vec![3, 1]);
        let parts = split(&doc, &SplitMode::MaxSize(1)).unwrap();
        assert_eq!(parts.len(), 4, "every page alone when nothing fits");
        let parts = split(&doc, &SplitMode::MaxSize(10_000_000)).unwrap();
        assert_eq!(parts.len(), 1);
        let ex = extract(&doc, &[2, 0]).unwrap();
        let t = all_text(&ex);
        assert!(t.find("Page three").unwrap() < t.find("Page one").unwrap());
    }

    /// Fields as "name=value" with their page.
    fn fields_of(bytes: &[u8]) -> Vec<(usize, String)> {
        let mut d = Document::open(bytes.to_vec(), "").unwrap();
        crate::pdf::forms::fields(&mut d).iter().map(|f| (f.page, format!("{}={}", f.name, f.value))).collect()
    }

    /// Two pages; a text field shown on both (one field, two boxes), a group
    /// of radio buttons on page 2, and a field only on page 1.
    fn shared_fields_pdf() -> Vec<u8> {
        let mut l = lowlevel::load(&text_pdf(&[&["Form page one"], &["Form page two"]])).unwrap();
        use lopdf::{dictionary, Object, StringFormat};
        let pages: Vec<_> = l.get_pages().values().copied().collect();
        let s = |t: &str| Object::String(t.as_bytes().to_vec(), StringFormat::Literal);
        let rect = |y: i64| Object::Array(vec![72.into(), y.into(), 272.into(), (y + 20).into()]);
        let both = l.new_object_id();
        let w: Vec<Object> = pages
            .iter()
            .map(|p| l.add_object(dictionary! {"Type" => "Annot", "Subtype" => "Widget", "Parent" => both, "Rect" => rect(600), "P" => *p, "F" => 4}).into())
            .collect();
        l.objects.insert(both, dictionary! {"FT" => "Tx", "T" => s("customer"), "V" => s("Blue Harbour"), "DA" => s("/Helv 12 Tf 0 g"), "Kids" => w.clone()}.into());
        let only = l.add_object(dictionary! {"Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => s("secret"), "V" => s("PIN 4711"), "DA" => s("/Helv 12 Tf 0 g"), "Rect" => rect(500), "P" => pages[0], "F" => 4});
        let font = l.add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"});
        l.get_dictionary_mut(pages[0]).unwrap().set("Annots", Object::Array(vec![w[0].clone(), only.into()]));
        l.get_dictionary_mut(pages[1]).unwrap().set("Annots", Object::Array(vec![w[1].clone()]));
        l.catalog_mut().unwrap().set(
            "AcroForm",
            dictionary! {"Fields" => vec![both.into(), only.into()], "DA" => s("/Helv 0 Tf 0 g"), "DR" => dictionary! {"Font" => dictionary! {"Helv" => font}}},
        );
        lowlevel::save(&mut l).unwrap()
    }

    /// Merged and extracted forms used to lose their fields: they still
    /// looked right but could no longer be filled in.
    #[test]
    fn forms_stay_fillable_after_merge_extract_and_split() {
        let _g = lock();
        let form = crate::demo::form_pdf_bytes("Application form", &["Full name", "Notes"]);
        let mut d = Document::open(form, "").unwrap();
        let name = crate::pdf::forms::fields(&mut d).into_iter().find(|f| f.name == "full_name").unwrap();
        crate::pdf::forms::set_text(&mut d, 0, name.annot, "Sara Ahmed").unwrap();
        let form = d.save(false).unwrap();
        let src = |b: &[u8], l: &str| Source { bytes: b.to_vec(), password: String::new(), label: l.into(), pages: vec![] };
        let m = merge(vec![src(&three(), "Cover"), src(&form, "A"), src(&form, "B")], true).unwrap();
        let f = fields_of(&m);
        assert_eq!(f.len(), 8, "{f:?}");
        assert!(f.contains(&(3, "full_name=Sara Ahmed".into())), "{f:?}");
        // The same name in another file is another field, not the same one twice.
        assert!(f.contains(&(4, "full_name_2=Sara Ahmed".into())), "{f:?}");
        let mut d = Document::open(m, "").unwrap();
        let first = crate::pdf::forms::fields(&mut d).into_iter().find(|f| f.name == "full_name").unwrap();
        crate::pdf::forms::set_text(&mut d, 3, first.annot, "Dara Omar").unwrap();
        let out = d.save(false).unwrap();
        let f = fields_of(&out);
        assert!(f.contains(&(3, "full_name=Dara Omar".into())) && f.contains(&(4, "full_name_2=Sara Ahmed".into())), "{f:?}");
        assert_eq!(outline_of(&out).len(), 3);

        let two = shared_fields_pdf();
        assert_eq!(fields_of(&two).len(), 3);
        let d = Document::open(two.clone(), "").unwrap();
        assert_eq!(fields_of(&extract(&d, &[1, 0]).unwrap()), vec![(0, "customer=Blue Harbour".into()), (1, "customer=Blue Harbour".into()), (1, "secret=PIN 4711".into())]);
        // A page left out takes its fields with it.
        let parts = split(&d, &SplitMode::Single).unwrap();
        assert_eq!(fields_of(&parts[1].bytes), vec![(0, "customer=Blue Harbour".into())]);
        assert!(!String::from_utf8_lossy(&lowlevel::raw_dump(&parts[1].bytes)).contains("4711"));
        assert_eq!(page_objects(&parts[1].bytes), 1);
        // Files without a form get none.
        let plain = extract(&Document::open(three(), "").unwrap(), &[0]).unwrap();
        assert_eq!(Document::open(plain, "").unwrap().form_type(), 0);
    }

    #[test]
    fn splitting_by_size_fills_the_parts_and_stays_quick() {
        let _g = lock();
        let lines: Vec<String> = (0..40).map(|i| format!("Row {i} of the price list, item {}", i * 7919)).collect();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let pages: Vec<&[&str]> = (0..400).map(|_| refs.as_slice()).collect();
        let doc = Document::open(text_pdf(&pages), "").unwrap();
        let limit = 150_000;
        let t = std::time::Instant::now();
        let parts = split(&doc, &SplitMode::MaxSize(limit)).unwrap();
        let took = t.elapsed();
        assert_eq!(parts.iter().flat_map(|p| p.pages.clone()).collect::<Vec<_>>(), (0..400).collect::<Vec<_>>());
        for (i, p) in parts.iter().enumerate() {
            assert!(p.bytes.len() as u64 <= limit, "part {i}: {}", p.bytes.len());
            if i + 1 < parts.len() {
                let mut more = p.pages.clone();
                more.push(more.last().unwrap() + 1);
                assert!(extract(&doc, &more).unwrap().len() as u64 > limit, "part {i} has room for another page");
            }
        }
        eprintln!("{} parts in {took:?}", parts.len());
        assert!(took.as_secs() < 60, "{took:?}");
    }

    #[test]
    fn duplicating_pages_of_a_protected_document() {
        let _g = lock();
        let p = crate::pdf::security::protect(&three(), "pw", "", Default::default()).unwrap();
        let mut d = Document::open(p, "pw").unwrap();
        duplicate(&mut d, &[1]).unwrap();
        assert!(page_text(&d, 2).contains("two"));
        let d = Document::open(d.save(false).unwrap(), "pw").unwrap();
        assert_eq!(d.page_count(), 4);
        assert!(page_text(&d, 2).contains("two") && page_text(&d, 3).contains("three"));
    }

    #[test]
    fn page_changes() {
        let _g = lock();
        let mut doc = Document::open(three(), "").unwrap();
        rotate(&doc, &[0, 2], 1).unwrap();
        assert_eq!(doc.page(0).unwrap().rotation(), 1);
        rotate(&doc, &[0], 3).unwrap();
        assert_eq!(doc.page(0).unwrap().rotation(), 0);
        reorder(&mut doc, &[2, 0, 1]).unwrap();
        assert!(page_text(&doc, 0).contains("three"));
        assert!(reorder(&mut doc, &[0, 0, 1]).is_err());
        insert_blank(&mut doc, 1, 2, Some(0)).unwrap();
        assert_eq!(doc.page_count(), 5);
        assert_eq!(page_text(&doc, 1), "");
        duplicate(&mut doc, &[0]).unwrap();
        assert_eq!(doc.page_count(), 6);
        assert!(page_text(&doc, 1).contains("three"));
        delete(&mut doc, &[1, 2, 3]).unwrap();
        assert_eq!(doc.page_count(), 3);
        assert!(delete(&mut doc, &[0, 1, 2]).is_err());
        let saved = doc.save(false).unwrap();
        let t = all_text(&saved);
        assert!(t.contains("Page one") && t.contains("Page two"));
    }

    #[test]
    fn images_become_pages() {
        let _g = lock();
        let dir = std::env::temp_dir().join(format!("pkf-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        let jpg = dir.join("b.jpg");
        image::RgbImage::from_fn(400, 200, |x, _| image::Rgb([(x % 255) as u8, 30, 200])).save(&png).unwrap();
        image::RgbImage::from_fn(300, 600, |_, y| image::Rgb([20, (y % 255) as u8, 90])).save(&jpg).unwrap();
        let bytes = images_to_pdf(&[png, jpg.clone()], ImagePage::A4, 36.0).unwrap();
        let doc = Document::open(bytes.clone(), "").unwrap();
        assert_eq!(doc.page_count(), 2);
        let (w, h) = doc.page_size(0).unwrap();
        assert!(w > h, "landscape page for a landscape image");
        // The JPEG is embedded as it was.
        let jpeg_bytes = std::fs::read(&jpg).unwrap();
        assert!(bytes.windows(64).any(|w| w == &jpeg_bytes[jpeg_bytes.len() - 64..]));
        let fit = images_to_pdf(&[jpg], ImagePage::FitImage, 0.0).unwrap();
        let d2 = Document::open(fit, "").unwrap();
        let (w, h) = d2.page_size(0).unwrap();
        assert!((w - 225.0).abs() < 1.0 && (h - 450.0).abs() < 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pages_per_sheet() {
        let _g = lock();
        let doc = Document::open(three(), "").unwrap();
        let out = n_up(&doc, 4, crate::pdf::A4).unwrap();
        let d = Document::open(out, "").unwrap();
        assert_eq!(d.page_count(), 1);
        assert!(page_text(&d, 0).contains("Page three"));
    }

    /// Three pages; page 1 links to page 3 and page 2; outline to pages 2 and 3.
    pub(crate) fn linked_pdf() -> Vec<u8> {
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 12 0 R >>".to_string(),
            "<< /Type /Pages /Kids [4 0 R 6 0 R 8 0 R] /Count 3 >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R /Annots [10 0 R 11 0 R] >>".into(),
            "<< >>\nstream\nBT /F1 14 Tf 72 740 Td (Page one) Tj ET\nendstream".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 7 0 R >>".into(),
            "<< >>\nstream\nBT /F1 14 Tf 72 740 Td (Page two) Tj ET\nendstream".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 9 0 R >>".into(),
            "<< >>\nstream\nBT /F1 14 Tf 72 740 Td (SECRET page three) Tj ET\nendstream".into(),
            "<< /Type /Annot /Subtype /Link /Rect [72 700 200 720] /Border [0 0 0] /Dest [8 0 R /XYZ 0 792 0] >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [72 600 200 620] /Border [0 0 0] /A << /S /GoTo /D [6 0 R /Fit] >> >>".into(),
            "<< /Type /Outlines /First 13 0 R /Last 14 0 R /Count 2 >>".into(),
            "<< /Title (Chapter two) /Parent 12 0 R /Next 14 0 R /Dest [6 0 R /Fit] >>".into(),
            "<< /Title (Chapter three) /Parent 12 0 R /Prev 13 0 R /Dest [8 0 R /Fit] >>".into(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            let o = if o.contains("stream\n") {
                let body = o.split("stream\n").nth(1).unwrap().trim_end_matches("\nendstream");
                format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len())
            } else {
                o.clone()
            };
            out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    fn links_of(bytes: &[u8]) -> Vec<Vec<String>> {
        let e = Document::open(bytes.to_vec(), "").unwrap();
        (0..e.page_count()).map(|p| e.page(p).unwrap().links().iter().map(|l| format!("{:?}", l.target)).collect()).collect()
    }

    fn page_objects(bytes: &[u8]) -> usize {
        let l = lowlevel::load(bytes).unwrap();
        l.objects
            .values()
            .filter(|o| o.as_dict().ok().and_then(|d| d.get(b"Type").ok()).and_then(|t| t.as_name().ok()) == Some(b"Page".as_slice()))
            .count()
    }

    fn outline_of(bytes: &[u8]) -> Vec<(String, Option<usize>, usize)> {
        let e = Document::open(bytes.to_vec(), "").unwrap();
        e.outline(100).iter().map(|o| (o.title.clone(), o.page, o.children.len())).collect()
    }

    #[test]
    fn links_and_bookmarks_survive_extract_split_and_merge() {
        let _g = lock();
        let src = linked_pdf();
        let d = Document::open(src.clone(), "").unwrap();
        // A link to a page copied later used to be lost.
        let out = extract(&d, &[0, 2]).unwrap();
        assert_eq!(links_of(&out), vec![vec!["Page(1, Some(792.0))".to_string()], vec![]]);
        assert_eq!(outline_of(&out), vec![("Chapter three".to_string(), Some(1), 0)]);
        assert_eq!(page_objects(&out), 2);
        let out = extract(&d, &[2, 0]).unwrap();
        assert_eq!(links_of(&out)[1], vec!["Page(0, Some(792.0))".to_string()]);
        // Links to pages left behind are removed, and nothing of those pages comes along.
        let out = extract(&d, &[0]).unwrap();
        assert_eq!(links_of(&out), vec![Vec::<String>::new()]);
        assert_eq!(page_objects(&out), 1);
        assert!(!String::from_utf8_lossy(&lowlevel::raw_dump(&out)).contains("SECRET"));
        assert!(outline_of(&out).is_empty());
        // Split parts keep their own bookmarks.
        let parts = split(&d, &SplitMode::EveryN(2)).unwrap();
        assert_eq!(outline_of(&parts[0].bytes), vec![("Chapter two".to_string(), Some(1), 0)]);
        assert_eq!(outline_of(&parts[1].bytes), vec![("Chapter three".to_string(), Some(0), 0)]);
        // Merge: each file's links point inside its own copy, bookmarks nest under the file.
        let m = merge(
            vec![
                Source { bytes: src.clone(), password: String::new(), label: "A".into(), pages: vec![] },
                Source { bytes: src.clone(), password: String::new(), label: "B".into(), pages: vec![] },
            ],
            true,
        )
        .unwrap();
        let l = links_of(&m);
        assert_eq!(l[0], vec!["Page(2, Some(792.0))".to_string(), "Page(1, None)".to_string()]);
        assert_eq!(l[3], vec!["Page(5, Some(792.0))".to_string(), "Page(4, None)".to_string()]);
        assert_eq!(outline_of(&m), vec![("A".to_string(), Some(0), 2), ("B".to_string(), Some(3), 2)]);
        let e = Document::open(m, "").unwrap();
        assert_eq!(e.outline(100)[1].children[1].page, Some(5));
        // Without file bookmarks the sources' own bookmarks are still kept.
        let m = merge(vec![Source { bytes: src, password: String::new(), label: "A".into(), pages: vec![1, 2] }], false).unwrap();
        assert_eq!(outline_of(&m), vec![("Chapter two".to_string(), Some(0), 0), ("Chapter three".to_string(), Some(1), 0)]);
    }
}
