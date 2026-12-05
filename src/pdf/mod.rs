//! PDF operations. Each works on an open [`Document`] (PDFium) or on the
//! bytes of a file (lopdf), and is tested on its own.

pub mod annot;
pub mod compare;
pub mod compress;
pub mod convert;
pub mod digsig;
pub mod forms;
pub mod lowlevel;
pub mod ocr;
pub mod organize;
pub mod print;
pub mod ranges;
pub mod redact;
pub mod search;
pub mod security;
pub mod stamp;
pub mod textdraw;

use crate::pdfium::{Document, PageObject, PdfRect};
use textdraw::{Align, Seg, Style};

/// Runs `f`, turning a panic (a bug met on a malformed file) into an error.
pub fn guarded<T>(what: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Err(format!("{what} failed: the file has an unexpected structure.")),
    }
}

/// An sRGB colour with alpha.
pub type Rgba8 = [u8; 4];

/// Adds an outline (from `textdraw`) to a page as one filled path,
/// transformed by `m`.
pub fn outline_object(segs: &[Seg], m: [f32; 6], color: Rgba8) -> Result<Option<PageObject>, String> {
    let t = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    let mut path: Option<PageObject> = None;
    for s in segs {
        match *s {
            Seg::M(x, y) => {
                let (x, y) = t(x, y);
                match &mut path {
                    Some(p) => p.move_to(x, y),
                    None => path = Some(PageObject::new_path(x, y)?),
                }
            }
            Seg::L(x, y) => {
                if let Some(p) = &mut path {
                    let (x, y) = t(x, y);
                    p.line_to(x, y);
                }
            }
            Seg::C(a, b, c, d, e, f) => {
                if let Some(p) = &mut path {
                    let (a, b) = t(a, b);
                    let (c, d) = t(c, d);
                    let (e, f) = t(e, f);
                    p.bezier_to(a, b, c, d, e, f);
                }
            }
            Seg::Z => {
                if let Some(p) = &mut path {
                    p.close_path();
                }
            }
        }
    }
    if let Some(p) = &mut path {
        p.set_draw_mode(2, false);
        p.set_fill(color);
    }
    Ok(path)
}

/// How added text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub color: Rgba8,
    pub style: Style,
    pub align: Align,
    /// Degrees, counter-clockwise.
    pub angle: f32,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            size: 12.0,
            color: [0, 0, 0, 255],
            style: Style::Regular,
            align: Align::Auto,
            angle: 0.0,
        }
    }
}

/// The size of `text` laid out in `style` (width, height in points).
pub fn measure(text: &str, style: &TextStyle) -> (f32, f32) {
    let o = textdraw::layout(text, style.size, style.style, style.align);
    (o.width, o.height)
}

/// Adds text to page content with its top-left corner at (x, top) before
/// rotation (rotation is about that corner). The letters are outlines; an
/// invisible copy of the text in an embedded font is laid over them so that
/// the page stays searchable and the text can be copied.
///
/// Returns the area covered (page space).
pub fn add_text(
    doc: &Document,
    page: &mut crate::pdfium::Page<'_>,
    text: &str,
    x: f32,
    top: f32,
    style: &TextStyle,
    searchable: bool,
) -> Result<PdfRect, String> {
    let o = textdraw::layout(text, style.size, style.style, style.align);
    let (s, c) = style.angle.to_radians().sin_cos();
    let m = [c, s, -s, c, x, top];
    if let Some(obj) = outline_object(&o.segs, m, style.color)? {
        page.insert(obj);
    }
    if searchable && !text.trim().is_empty() {
        add_invisible_lines(doc, page, &o, m, style)?;
    }
    let corners = [(0.0, 0.0), (o.width, 0.0), (0.0, -o.height), (o.width, -o.height)];
    let pts: Vec<(f32, f32)> = corners
        .iter()
        .map(|&(u, v)| (m[0] * u + m[2] * v + m[4], m[1] * u + m[3] * v + m[5]))
        .collect();
    let xs = pts.iter().map(|p| p.0);
    let ys = pts.iter().map(|p| p.1);
    Ok(PdfRect::new(
        xs.clone().fold(f32::MAX, f32::min),
        ys.clone().fold(f32::MAX, f32::min),
        xs.fold(f32::MIN, f32::max),
        ys.fold(f32::MIN, f32::max),
    ))
}

/// Invisible (render mode 3) text over each laid-out line, stretched to the
/// line's width, so search and copy find it.
fn add_invisible_lines(
    doc: &Document,
    page: &mut crate::pdfium::Page<'_>,
    o: &textdraw::Outline,
    m: [f32; 6],
    style: &TextStyle,
) -> Result<(), String> {
    let all: String = o.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
    let font = if textdraw::is_win_ansi(&all) {
        doc.standard_font("Helvetica")
    } else {
        textdraw::font_for(&all, Style::Regular).and_then(|bytes| doc.load_font(&bytes, true))
    };
    let Some(font) = font else { return Ok(()) };
    for line in &o.lines {
        if line.text.trim().is_empty() || line.width <= 0.0 {
            continue;
        }
        if !line.words.is_empty() {
            // One object per word, so the boxes follow the drawn letters.
            for (word, x0, x1) in &line.words {
                if x1 - x0 <= 0.0 {
                    continue;
                }
                let mut obj = doc.new_text(&font, style.size, word)?;
                obj.set_text_render_mode(crate::pdfium::ffi::TEXT_RENDER_INVISIBLE);
                let natural = obj.bounds().map(|b| b.width()).unwrap_or(0.0);
                // Trailing spaces have no ink; stretch by the letters only.
                let ink = {
                    let probe = doc.new_text(&font, style.size, word.trim_end())?;
                    probe.bounds().map(|b| b.width()).unwrap_or(natural)
                };
                let _ = natural;
                let sx = if ink > 0.1 { (x1 - x0) / ink } else { 1.0 };
                let local = [sx, 0.0, 0.0, 1.0, line.x + x0, line.baseline];
                obj.set_matrix(concat(local, m));
                page.insert(obj);
            }
            continue;
        }
        let mut obj = doc.new_text(&font, style.size, &textdraw::visual_order(&line.text))?;
        obj.set_text_render_mode(crate::pdfium::ffi::TEXT_RENDER_INVISIBLE);
        // Natural width of the invisible text, to stretch it over the outlines.
        let natural = obj.bounds().map(|b| b.width()).unwrap_or(0.0);
        let sx = if natural > 0.1 { line.width / natural } else { 1.0 };
        // Local line transform (scale x, move to the baseline), then the block's.
        let local = [sx, 0.0, 0.0, 1.0, line.x, line.baseline];
        obj.set_matrix(concat(local, m));
        page.insert(obj);
    }
    Ok(())
}

/// `a` then `b` (row-vector convention used by PDF: p' = p·a·b).
pub fn concat(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// Inverse of an affine matrix.
pub fn invert(m: [f32; 6]) -> Option<[f32; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-9 {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)])
}

/// Applies a matrix to a point.
pub fn apply(m: [f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// A short human file size ("1.4 MB").
pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} bytes")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", b / 1024.0 / 1024.0 / 1024.0)
    }
}

/// Standard page sizes in points.
pub const A4: (f32, f32) = (595.28, 841.89);
pub const LETTER: (f32, f32) = (612.0, 792.0);
pub const A3: (f32, f32) = (841.89, 1190.55);
pub const A5: (f32, f32) = (419.53, 595.28);
pub const LEGAL: (f32, f32) = (612.0, 1008.0);

#[cfg(test)]
pub(crate) mod testutil {
    use crate::pdfium::Document;

    /// A test PDF with `pages` pages of Helvetica text lines.
    pub fn text_pdf(lines_per_page: &[&[&str]]) -> Vec<u8> {
        let mut objs: Vec<String> = vec![String::new(), String::new()];
        let mut kids = Vec::new();
        // 1: catalog, 2: pages, 3: font; then page/content pairs.
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
        for lines in lines_per_page {
            let mut content = String::from("BT /F1 14 Tf 72 740 Td 18 TL\n");
            for l in *lines {
                let esc = l.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
                content.push_str(&format!("({esc}) Tj T*\n"));
            }
            content.push_str("ET");
            let page_id = objs.len() + 1;
            kids.push(format!("{page_id} 0 R"));
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                page_id + 1
            ));
            objs.push(format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), content));
        }
        objs[0] = "<< /Type /Catalog /Pages 2 0 R >>".into();
        objs[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), kids.len());
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
        );
        out
    }

    pub fn page_text(doc: &Document, page: usize) -> String {
        doc.page(page).unwrap().text().unwrap().text()
    }

    pub fn all_text(bytes: &[u8]) -> String {
        let doc = Document::open(bytes.to_vec(), "").unwrap();
        (0..doc.page_count()).map(|p| page_text(&doc, p)).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::lock;

    #[test]
    fn added_kurdish_text_is_drawn_and_searchable() {
        let _g = lock();
        let doc = Document::open(testutil::text_pdf(&[&["Original"]]), "").unwrap();
        {
            let mut page = doc.page(0).unwrap();
            let r = add_text(&doc, &mut page, "پسوولەی فرۆشتن", 72.0, 500.0, &TextStyle { size: 20.0, ..Default::default() }, true).unwrap();
            assert!(r.width() > 50.0);
            add_text(&doc, &mut page, "Page 1 of 2", 72.0, 100.0, &TextStyle::default(), true).unwrap();
            page.generate_content().unwrap();
        }
        let bytes = doc.save(false).unwrap();
        let text = testutil::all_text(&bytes);
        assert!(text.contains("پسوولەی فرۆشتن"), "text: {text}");
        assert!(text.contains("Page 1 of 2"));
        assert!(text.contains("Original"));
    }

    #[test]
    fn matrix_helpers() {
        let m = [2.0, 0.0, 0.0, 3.0, 10.0, 20.0];
        let inv = invert(m).unwrap();
        let (x, y) = apply(m, 1.0, 1.0);
        let (u, v) = apply(inv, x, y);
        assert!((u - 1.0).abs() < 1e-5 && (v - 1.0).abs() < 1e-5);
        let t = concat([1.0, 0.0, 0.0, 1.0, 5.0, 0.0], m);
        assert_eq!(apply(t, 0.0, 0.0), (20.0, 20.0));
    }
}
