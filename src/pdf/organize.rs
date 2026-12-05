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
    let mut marks = Vec::new();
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
        marks.push((s.label.clone(), at));
    }
    if out.page_count() == 0 {
        return Err("The files have no pages.".into());
    }
    let bytes = out.save(false)?;
    if bookmarks && marks.len() > 1 {
        lowlevel::add_outline(&bytes, &marks)
    } else {
        Ok(bytes)
    }
}

/// A copy of some pages as a new document.
pub fn extract(doc: &Document, pages: &[usize]) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("Choose at least one page.".into());
    }
    let mut out = Document::new()?;
    out.import_pages(doc, pages, 0)?;
    out.save(false)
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
            // Greedy: grow the current part until it would pass the limit.
            let mut groups: Vec<Vec<usize>> = Vec::new();
            let mut cur: Vec<usize> = Vec::new();
            for p in 0..n {
                cur.push(p);
                if cur.len() > 1 {
                    let size = extract(doc, &cur)?.len() as u64;
                    if size > *limit {
                        cur.pop();
                        groups.push(std::mem::take(&mut cur));
                        cur.push(p);
                    }
                }
            }
            if !cur.is_empty() {
                groups.push(cur);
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
                bytes: extract(doc, &g)?,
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
    let bytes = doc.save(false)?;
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
    /// The page takes the size of each image (at 96 dpi when the image has no DPI).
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
        3 => img = img.rotate180(),
        6 => img = img.rotate90(),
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
}
