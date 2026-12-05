//! Comparing two PDFs: a word-level text difference per page and a visual
//! overlay that shows where the pages differ.

use crate::pdfium::{Document, RenderRequest, Rgba};
use similar::{ChangeTag, TextDiff};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Same,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub change: Change,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageDiff {
    pub pieces: Vec<Piece>,
    pub added_words: usize,
    pub removed_words: usize,
}

impl PageDiff {
    pub fn identical(&self) -> bool {
        self.added_words == 0 && self.removed_words == 0
    }
}

/// Word-level difference of two texts.
pub fn diff_text(old: &str, new: &str) -> PageDiff {
    let old = old.replace("\r\n", "\n");
    let new = new.replace("\r\n", "\n");
    let d = TextDiff::configure().timeout(std::time::Duration::from_secs(5)).diff_words(&old, &new);
    let mut out = PageDiff::default();
    for c in d.iter_all_changes() {
        let change = match c.tag() {
            ChangeTag::Equal => Change::Same,
            ChangeTag::Insert => Change::Added,
            ChangeTag::Delete => Change::Removed,
        };
        let text = c.value().to_string();
        if !text.trim().is_empty() {
            match change {
                Change::Added => out.added_words += 1,
                Change::Removed => out.removed_words += 1,
                Change::Same => {}
            }
        }
        match out.pieces.last_mut() {
            Some(p) if p.change == change => p.text.push_str(&text),
            _ => out.pieces.push(Piece { change, text }),
        }
    }
    out
}

fn page_text(doc: &Document, i: usize) -> String {
    doc.page(i).ok().and_then(|p| p.text().ok().map(|t| t.text())).unwrap_or_default()
}

/// Text differences page by page (pages missing on one side count as all
/// added or removed).
pub fn diff_documents(a: &Document, b: &Document) -> Vec<PageDiff> {
    let n = a.page_count().max(b.page_count());
    (0..n)
        .map(|i| {
            let ta = if i < a.page_count() { page_text(a, i) } else { String::new() };
            let tb = if i < b.page_count() { page_text(b, i) } else { String::new() };
            diff_text(&ta, &tb)
        })
        .collect()
}

/// A visual comparison of page `i` of both documents at `scale`: unchanged
/// ink is grey, ink only in the first file is red and ink only in the second
/// is blue. Returns the image and the share of pixels that differ.
pub fn overlay(a: &Document, b: &Document, i: usize, scale: f32) -> Result<(Rgba, f32), String> {
    let render = |d: &Document| -> Result<Option<Rgba>, String> {
        if i >= d.page_count() {
            return Ok(None);
        }
        d.page(i)?.render(&RenderRequest { scale, region: None, opts: Default::default() }).map(Some)
    };
    let ra = render(a)?;
    let rb = render(b)?;
    let (w, h) = match (&ra, &rb) {
        (Some(x), Some(y)) => (x.width.max(y.width), x.height.max(y.height)),
        (Some(x), None) | (None, Some(x)) => (x.width, x.height),
        (None, None) => return Err("Neither file has this page.".into()),
    };
    let lum = |img: &Option<Rgba>, x: u32, y: u32| -> u8 {
        match img {
            Some(m) if x < m.width && y < m.height => {
                let k = ((y * m.width + x) * 4) as usize;
                ((m.pixels[k] as u32 * 30 + m.pixels[k + 1] as u32 * 59 + m.pixels[k + 2] as u32 * 11) / 100) as u8
            }
            _ => 255,
        }
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let mut differ = 0usize;
    for y in 0..h {
        for x in 0..w {
            let (la, lb) = (lum(&ra, x, y), lum(&rb, x, y));
            let k = ((y * w + x) * 4) as usize;
            let c = if la.abs_diff(lb) < 40 {
                // Same: faded grey.
                let g = 255 - (255 - la.min(lb)) / 3;
                [g, g, g]
            } else if la < lb {
                differ += 1;
                let t = 255 - la;
                [255, 255 - t, 255 - t]
            } else {
                differ += 1;
                let t = 255 - lb;
                [255 - t, 255 - t / 2, 255]
            };
            px[k..k + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    Ok((Rgba { width: w, height: h, pixels: px }, differ as f32 / (w * h).max(1) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::text_pdf;
    use crate::pdfium::lock;

    #[test]
    fn words_and_pixels() {
        let d = diff_text("The total is 380 dollars", "The total is 420 dollars today");
        assert_eq!(d.removed_words, 1);
        assert_eq!(d.added_words, 2);
        assert!(d.pieces.iter().any(|p| p.change == Change::Removed && p.text.contains("380")));
        assert!(diff_text("a b", "a b").identical());
        let k = diff_text("سڵاو هاوڕێ", "سڵاو هاوڕێیان");
        assert_eq!((k.removed_words, k.added_words), (1, 1));

        let _g = lock();
        let a = Document::open(text_pdf(&[&["Same line", "Total 380"], &["Page two"]]), "").unwrap();
        let b = Document::open(text_pdf(&[&["Same line", "Total 420"]]), "").unwrap();
        let pages = diff_documents(&a, &b);
        assert_eq!(pages.len(), 2);
        assert!(!pages[0].identical());
        assert!(pages[1].removed_words >= 2);
        let (img, share) = overlay(&a, &b, 0, 0.5).unwrap();
        assert!(share > 0.0 && share < 0.05, "{share}");
        assert!(img.pixels.chunks(4).any(|p| p[0] == 255 && p[1] < 150));
        let (_, same) = overlay(&a, &a, 0, 0.5).unwrap();
        assert_eq!(same, 0.0);
    }
}
