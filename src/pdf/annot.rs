//! Annotations: highlight, underline, strikeout, squiggly, sticky notes,
//! freehand ink, rectangles, ellipses, lines and arrows, text boxes and
//! stamps. All are standard PDF annotations with appearance streams, so
//! other PDF readers show and edit them.

use super::textdraw::{self, Align, Style};
use super::Rgba8;
use crate::pdfium::{ffi, Page, PdfRect};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Markup {
    Highlight,
    Underline,
    StrikeOut,
    Squiggly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    Rect,
    Ellipse,
    Line,
    Arrow,
}

/// PDF date string for now ("D:20261205120000Z").
pub fn pdf_date_now() -> String {
    // SAFETY: plain system call.
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTime() };
    format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn stamp_common(a: &mut crate::pdfium::Annot, author: &str, note: &str) {
    a.set_flags(ffi::ANNOT_FLAG_PRINT);
    a.set_string("M", &pdf_date_now());
    if !author.trim().is_empty() {
        a.set_string("T", author.trim());
    }
    if !note.is_empty() {
        a.set_string("Contents", note);
    }
}

fn rgb(c: Rgba8) -> String {
    format!("{:.3} {:.3} {:.3}", c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
}

/// Text markup over the given line boxes (one quad per box).
pub fn add_markup(page: &mut Page<'_>, kind: Markup, boxes: &[PdfRect], color: Rgba8, author: &str, note: &str) -> Result<(), String> {
    if boxes.is_empty() {
        return Err("Select some text first.".into());
    }
    let sub = match kind {
        Markup::Highlight => ffi::ANNOT_HIGHLIGHT,
        Markup::Underline => ffi::ANNOT_UNDERLINE,
        Markup::StrikeOut => ffi::ANNOT_STRIKEOUT,
        Markup::Squiggly => ffi::ANNOT_SQUIGGLY,
    };
    let mut a = page.create_annot(sub)?;
    let mut bound = boxes[0];
    for b in boxes {
        a.add_quad(*b);
        bound = bound.union(b);
    }
    a.set_rect(bound);
    a.set_color(color);
    stamp_common(&mut a, author, note);
    // Appearance: highlights multiply over the text; lines follow each box.
    let mut ap = String::new();
    match kind {
        Markup::Highlight => {
            ap.push_str(&format!("{} rg\n", rgb(color)));
            for b in boxes {
                ap.push_str(&format!("{:.2} {:.2} {:.2} {:.2} re f\n", b.left, b.bottom, b.width(), b.height()));
            }
        }
        Markup::Underline | Markup::StrikeOut => {
            ap.push_str(&format!("{} RG\n", rgb(color)));
            for b in boxes {
                let w = (b.height() * 0.07).max(0.6);
                let y = if kind == Markup::Underline { b.bottom + w } else { b.bottom + b.height() * 0.42 };
                ap.push_str(&format!("{w:.2} w {:.2} {y:.2} m {:.2} {y:.2} l S\n", b.left, b.right));
            }
        }
        Markup::Squiggly => {
            ap.push_str(&format!("{} RG\n", rgb(color)));
            for b in boxes {
                let w = (b.height() * 0.06).max(0.5);
                let amp = (b.height() * 0.08).max(1.0);
                let step = amp * 1.5;
                let y = b.bottom + amp;
                ap.push_str(&format!("{w:.2} w {:.2} {y:.2} m\n", b.left));
                let mut x = b.left;
                let mut up = true;
                while x < b.right {
                    x = (x + step).min(b.right);
                    let yy = if up { y + amp } else { y - amp * 0.2 };
                    ap.push_str(&format!("{x:.2} {yy:.2} l\n"));
                    up = !up;
                }
                ap.push_str("S\n");
            }
        }
    }
    if kind == Markup::Highlight {
        // PDFium writes highlight appearances itself with the Multiply blend
        // mode (text stays fully readable); a tiny render makes it do so now.
        drop(a);
        let _ = page.render(&crate::pdfium::RenderRequest {
            scale: 0.01,
            region: Some([0, 0, 1, 1]),
            opts: Default::default(),
        });
        return Ok(());
    }
    a.set_appearance(&ap);
    Ok(())
}

/// A sticky note (comment) at a point.
pub fn add_note(page: &mut Page<'_>, x: f32, y: f32, text: &str, color: Rgba8, author: &str) -> Result<(), String> {
    let mut a = page.create_annot(ffi::ANNOT_TEXT)?;
    let r = PdfRect::new(x, y - 22.0, x + 22.0, y);
    a.set_rect(r);
    a.set_color(color);
    a.set_string("Name", "Comment");
    stamp_common(&mut a, author, text);
    // A speech bubble.
    let ap = format!(
        "{c} rg 0.25 0.25 0.25 RG 1 w\n{l} {b2} m {r1} {b2} l {r1} {t1} l {l} {t1} l h B\n{l3} {b2} m {l4} {b0} l {l5} {b2} l f\n0.25 0.25 0.25 rg\n{l2} {y1} m {r2} {y1} l S {l2} {y2} m {r2} {y2} l S {l2} {y3} m {r3} {y3} l S\n",
        c = rgb(color),
        l = r.left + 2.0,
        r1 = r.right - 2.0,
        b2 = r.bottom + 6.0,
        t1 = r.top - 2.0,
        l3 = r.left + 5.0,
        l4 = r.left + 4.0,
        b0 = r.bottom + 1.0,
        l5 = r.left + 10.0,
        l2 = r.left + 5.0,
        r2 = r.right - 5.0,
        r3 = r.right - 9.0,
        y1 = r.top - 6.5,
        y2 = r.top - 10.5,
        y3 = r.top - 14.5,
    );
    a.set_appearance(&ap);
    Ok(())
}

/// Freehand drawing: one or more strokes of points.
pub fn add_ink(page: &mut Page<'_>, strokes: &[Vec<(f32, f32)>], color: Rgba8, width: f32, author: &str) -> Result<(), String> {
    let strokes: Vec<&Vec<(f32, f32)>> = strokes.iter().filter(|s| !s.is_empty()).collect();
    if strokes.is_empty() {
        return Err("Nothing was drawn.".into());
    }
    let mut a = page.create_annot(ffi::ANNOT_INK)?;
    let mut bound: Option<PdfRect> = None;
    let mut ap = format!("{} RG {width:.2} w 1 J 1 j\n", rgb(color));
    for s in &strokes {
        a.add_ink_stroke(s);
        for (i, &(x, y)) in s.iter().enumerate() {
            let p = PdfRect::new(x - width, y - width, x + width, y + width);
            bound = Some(bound.map(|b| b.union(&p)).unwrap_or(p));
            ap.push_str(&format!("{x:.2} {y:.2} {}\n", if i == 0 { "m" } else { "l" }));
        }
        if s.len() == 1 {
            let (x, y) = s[0];
            ap.push_str(&format!("{:.2} {y:.2} l\n", x + 0.01));
        }
        ap.push_str("S\n");
    }
    let bound = bound.unwrap_or_default();
    a.set_rect(bound);
    a.set_color(color);
    a.set_border(width);
    stamp_common(&mut a, author, "");
    a.set_appearance(&ap);
    Ok(())
}

/// A rectangle, ellipse, line or arrow from `from` to `to`.
#[allow(clippy::too_many_arguments)]
pub fn add_shape(
    page: &mut Page<'_>,
    shape: Shape,
    from: (f32, f32),
    to: (f32, f32),
    color: Rgba8,
    width: f32,
    fill: Option<Rgba8>,
    author: &str,
) -> Result<(), String> {
    let r = PdfRect::new(from.0, from.1, to.0, to.1);
    match shape {
        Shape::Rect | Shape::Ellipse => {
            if r.width() < 1.0 || r.height() < 1.0 {
                return Err("Drag to draw the shape.".into());
            }
            let sub = if shape == Shape::Rect { ffi::ANNOT_SQUARE } else { ffi::ANNOT_CIRCLE };
            let mut a = page.create_annot(sub)?;
            let outer = PdfRect::new(r.left - width / 2.0, r.bottom - width / 2.0, r.right + width / 2.0, r.top + width / 2.0);
            a.set_rect(outer);
            a.set_color(color);
            if let Some(f) = fill {
                a.set_interior_color(f);
            }
            a.set_border(width);
            stamp_common(&mut a, author, "");
            let paint = if fill.is_some() { "B" } else { "S" };
            let mut ap = format!("{} RG {width:.2} w\n", rgb(color));
            if let Some(f) = fill {
                ap.push_str(&format!("{} rg\n", rgb(f)));
            }
            if shape == Shape::Rect {
                ap.push_str(&format!("{:.2} {:.2} {:.2} {:.2} re {paint}\n", r.left, r.bottom, r.width(), r.height()));
            } else {
                // Four Bézier arcs.
                let (cx, cy, rx, ry) = ((r.left + r.right) / 2.0, (r.bottom + r.top) / 2.0, r.width() / 2.0, r.height() / 2.0);
                let k = 0.5523;
                ap.push_str(&format!(
                    "{x0:.2} {cy:.2} m {x0:.2} {a1:.2} {b1:.2} {y1:.2} {cx:.2} {y1:.2} c {b2:.2} {y1:.2} {x1:.2} {a1:.2} {x1:.2} {cy:.2} c {x1:.2} {a2:.2} {b2:.2} {y0:.2} {cx:.2} {y0:.2} c {b1:.2} {y0:.2} {x0:.2} {a2:.2} {x0:.2} {cy:.2} c {paint}\n",
                    x0 = cx - rx,
                    x1 = cx + rx,
                    y0 = cy - ry,
                    y1 = cy + ry,
                    a1 = cy + k * ry,
                    a2 = cy - k * ry,
                    b1 = cx - k * rx,
                    b2 = cx + k * rx,
                ));
            }
            a.set_appearance(&ap);
            Ok(())
        }
        Shape::Line | Shape::Arrow => {
            let len = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
            if len < 2.0 {
                return Err("Drag to draw the line.".into());
            }
            let mut strokes = vec![vec![from, to]];
            if shape == Shape::Arrow {
                let (dx, dy) = ((to.0 - from.0) / len, (to.1 - from.1) / len);
                let head = (width * 4.0).max(8.0);
                let (s, c) = (0.5f32.sin(), 0.5f32.cos());
                let back = |sx: f32| -> (f32, f32) {
                    let (rx, ry) = (-dx * c - sx * -dy * s, -dy * c - sx * dx * s);
                    (to.0 + rx * head, to.1 + ry * head)
                };
                strokes.push(vec![back(1.0), to, back(-1.0)]);
            }
            add_ink(page, &strokes, color, width, author)
        }
    }
}

/// A text box (FreeText annotation). The appearance is drawn from outlines
/// so every script shows correctly; the text itself is kept in /Contents.
#[allow(clippy::too_many_arguments)]
pub fn add_text_box(
    page: &mut Page<'_>,
    x: f32,
    top: f32,
    text: &str,
    size: f32,
    color: Rgba8,
    background: Option<Rgba8>,
    author: &str,
) -> Result<PdfRect, String> {
    if text.trim().is_empty() {
        return Err("Type some text first.".into());
    }
    let mut a = page.create_annot(ffi::ANNOT_FREETEXT)?;
    a.set_color(color);
    a.set_string("DA", &format!("{} rg /Helv {size:.1} Tf", rgb(color)));
    a.set_border(0.0);
    stamp_common(&mut a, author, text);
    draw_text_box(&mut a, x, top, text, size, color, background)
}

/// Ready-made stamps.
pub const STAMPS: [(&str, [u8; 3]); 10] = [
    ("APPROVED", [0x1a, 0x8a, 0x3a]),
    ("REJECTED", [0xc6, 0x28, 0x28]),
    ("DRAFT", [0x1d, 0x4e, 0xd8]),
    ("CONFIDENTIAL", [0xc6, 0x28, 0x28]),
    ("FINAL", [0x1a, 0x8a, 0x3a]),
    ("PAID", [0x1a, 0x8a, 0x3a]),
    ("RECEIVED", [0x1d, 0x4e, 0xd8]),
    ("COPY", [0x55, 0x55, 0x55]),
    ("پەسەندکرا", [0x1a, 0x8a, 0x3a]),
    ("تم الدفع", [0x1a, 0x8a, 0x3a]),
];

/// A stamp (rounded frame with bold text) centred at (cx, cy).
pub fn add_stamp(page: &mut Page<'_>, cx: f32, cy: f32, label: &str, color: [u8; 3], size: f32, author: &str) -> Result<PdfRect, String> {
    let o = textdraw::layout(label, size, Style::Bold, Align::Center);
    let pad = size * 0.45;
    let (w, h) = (o.width + 2.0 * pad, o.height + 1.2 * pad);
    let r = PdfRect::new(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0);
    let mut a = page.create_annot(ffi::ANNOT_STAMP)?;
    a.set_rect(r);
    a.set_color([color[0], color[1], color[2], 255]);
    a.set_string("Name", "Draft");
    stamp_common(&mut a, author, label);
    let c = rgb([color[0], color[1], color[2], 255]);
    let lw = (size * 0.12).max(1.5);
    let rad = (size * 0.35).min(h / 2.0);
    let (x0, y0, x1, y1) = (r.left + lw, r.bottom + lw, r.right - lw, r.top - lw);
    let k = 0.5523 * rad;
    let ap = format!(
        "{c} RG {lw:.2} w\n{a:.2} {y0:.2} m {b:.2} {y0:.2} l {bk:.2} {y0:.2} {x1:.2} {ck:.2} {x1:.2} {cc:.2} c {x1:.2} {d:.2} l {x1:.2} {dk:.2} {bk:.2} {y1:.2} {b:.2} {y1:.2} c {a:.2} {y1:.2} l {ak:.2} {y1:.2} {x0:.2} {dk:.2} {x0:.2} {d:.2} c {x0:.2} {cc:.2} l {x0:.2} {ck:.2} {ak:.2} {y0:.2} {a:.2} {y0:.2} c h S\n{c} rg\n{text}",
        a = x0 + rad,
        b = x1 - rad,
        cc = y0 + rad,
        d = y1 - rad,
        ak = x0 + rad - k,
        bk = x1 - rad + k,
        ck = y0 + rad - k,
        dk = y1 - rad + k,
        text = textdraw::to_content(&o.segs, [1.0, 0.0, 0.0, 1.0, r.left + pad, r.top - pad * 0.6]),
    );
    a.set_appearance(&ap);
    Ok(r)
}

/// What the app shows about an annotation.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub index: usize,
    pub kind: &'static str,
    pub rect: PdfRect,
    pub contents: String,
    pub author: String,
    pub color: Option<Rgba8>,
    /// Can be moved by changing its rectangle.
    pub movable: bool,
}

pub fn kind_name(subtype: i32) -> &'static str {
    match subtype {
        ffi::ANNOT_TEXT => "Note",
        ffi::ANNOT_LINK => "Link",
        ffi::ANNOT_FREETEXT => "Text box",
        ffi::ANNOT_LINE => "Line",
        ffi::ANNOT_SQUARE => "Rectangle",
        ffi::ANNOT_CIRCLE => "Ellipse",
        ffi::ANNOT_HIGHLIGHT => "Highlight",
        ffi::ANNOT_UNDERLINE => "Underline",
        ffi::ANNOT_SQUIGGLY => "Squiggly",
        ffi::ANNOT_STRIKEOUT => "Strikeout",
        ffi::ANNOT_STAMP => "Stamp",
        ffi::ANNOT_INK => "Drawing",
        ffi::ANNOT_POPUP => "Popup",
        ffi::ANNOT_WIDGET => "Form field",
        ffi::ANNOT_REDACT => "Redaction mark",
        _ => "Annotation",
    }
}

/// The annotations a user works with (not links, popups or form fields).
pub fn list(page: &Page<'_>) -> Vec<Info> {
    let mut out = Vec::new();
    for i in 0..page.annot_count() {
        let Some(a) = page.annot(i) else { continue };
        let st = a.subtype();
        if matches!(st, ffi::ANNOT_LINK | ffi::ANNOT_POPUP | ffi::ANNOT_WIDGET) {
            continue;
        }
        if a.flags() & ffi::ANNOT_FLAG_HIDDEN != 0 {
            continue;
        }
        let Some(rect) = a.rect() else { continue };
        out.push(Info {
            index: i,
            kind: kind_name(st),
            rect,
            contents: a.string("Contents"),
            author: a.string("T"),
            color: a.color(),
            movable: matches!(st, ffi::ANNOT_TEXT | ffi::ANNOT_FREETEXT | ffi::ANNOT_SQUARE | ffi::ANNOT_CIRCLE | ffi::ANNOT_STAMP),
        });
    }
    out
}

/// Removes an annotation (and its popup, if it has one).
pub fn delete(page: &mut Page<'_>, index: usize) -> Result<(), String> {
    if !page.remove_annot(index) {
        return Err("The annotation could not be removed.".into());
    }
    Ok(())
}

/// Moves an annotation by (dx, dy) points (notes, text boxes, shapes, stamps).
pub fn move_by(page: &mut Page<'_>, index: usize, dx: f32, dy: f32) -> Result<(), String> {
    let mut a = page.annot(index).ok_or("The annotation is gone.")?;
    let r = a.rect().ok_or("The annotation has no area.")?;
    a.set_rect(PdfRect::new(r.left + dx, r.bottom + dy, r.right + dx, r.top + dy));
    Ok(())
}

/// Changes the comment text of an annotation.
pub fn set_contents(page: &mut Page<'_>, index: usize, text: &str) -> Result<(), String> {
    let mut a = page.annot(index).ok_or("The annotation is gone.")?;
    if a.subtype() == ffi::ANNOT_FREETEXT {
        // The text of a comment box is drawn on the page: draw the new one.
        let r = a.rect().ok_or("The annotation has no area.")?;
        let da = a.string("DA");
        let (size, color) = parse_da(&da);
        draw_text_box(&mut a, r.left, r.top, text, size, color, da.contains("rg /Helv ").then_some(BOX_PAPER))?;
    }
    a.set_string("Contents", text);
    a.set_string("M", &pdf_date_now());
    Ok(())
}

/// Text size and colour of a default appearance ("0.9 0.2 0.2 rg /Helv 12 Tf").
fn parse_da(da: &str) -> (f32, Rgba8) {
    let words: Vec<&str> = da.split_whitespace().collect();
    let num = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok());
    let mut out = (12.0, [0, 0, 0, 255]);
    for (i, w) in words.iter().enumerate() {
        if *w == "Tf" && i >= 1 {
            out.0 = num(i - 1).filter(|s| *s >= 1.0).unwrap_or(12.0);
        }
        if *w == "rg" && i >= 3 {
            let c = |k: usize| (num(i - k).unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8;
            out.1 = [c(3), c(2), c(1), 255];
        }
    }
    out
}

/// The background of comment boxes made here.
pub const BOX_PAPER: Rgba8 = [255, 255, 230, 255];

/// Sizes a text box to its text and draws it with its top-left corner at
/// (x, top).
fn draw_text_box(a: &mut crate::pdfium::Annot, x: f32, top: f32, text: &str, size: f32, color: Rgba8, background: Option<Rgba8>) -> Result<PdfRect, String> {
    if text.trim().is_empty() {
        return Err("Type some text first.".into());
    }
    let o = textdraw::layout(text, size, Style::Regular, Align::Auto);
    let pad = (size * 0.3).max(2.0);
    let r = PdfRect::new(x, top - o.height - 2.0 * pad, x + o.width + 2.0 * pad, top);
    a.set_rect(r);
    let mut ap = String::new();
    if let Some(bg) = background {
        ap.push_str(&format!("{} rg {:.2} {:.2} {:.2} {:.2} re f\n", rgb(bg), r.left, r.bottom, r.width(), r.height()));
    }
    ap.push_str(&format!("{} rg\n", rgb(color)));
    ap.push_str(&textdraw::to_content(&o.segs, [1.0, 0.0, 0.0, 1.0, x + pad, top - pad]));
    a.set_appearance(&ap);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::text_pdf;
    use crate::pdfium::{lock, Document};

    #[test]
    fn annotations_are_saved_with_appearances() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["Some text to mark"]]), "").unwrap();
        {
            let mut p = doc.page(0).unwrap();
            add_markup(&mut p, Markup::Highlight, &[PdfRect::new(72.0, 736.0, 200.0, 752.0)], [255, 230, 0, 255], "Tester", "check").unwrap();
            add_markup(&mut p, Markup::StrikeOut, &[PdfRect::new(72.0, 736.0, 120.0, 752.0)], [220, 0, 0, 255], "", "").unwrap();
            add_markup(&mut p, Markup::Squiggly, &[PdfRect::new(72.0, 736.0, 120.0, 752.0)], [0, 120, 0, 255], "", "").unwrap();
            add_note(&mut p, 300.0, 700.0, "تێبینی: Please review", [255, 210, 0, 255], "").unwrap();
            add_ink(&mut p, &[vec![(100.0, 100.0), (150.0, 140.0), (200.0, 100.0)]], [0, 0, 255, 255], 2.0, "").unwrap();
            add_shape(&mut p, Shape::Ellipse, (300.0, 300.0), (400.0, 360.0), [200, 0, 0, 255], 2.0, None, "").unwrap();
            add_shape(&mut p, Shape::Arrow, (300.0, 200.0), (400.0, 260.0), [200, 0, 0, 255], 2.0, None, "").unwrap();
            add_shape(&mut p, Shape::Rect, (50.0, 50.0), (90.0, 80.0), [0, 0, 0, 255], 1.0, Some([200, 200, 255, 255]), "").unwrap();
            add_text_box(&mut p, 72.0, 600.0, "Hello\nسڵاو", 14.0, [0, 0, 0, 255], Some([255, 255, 220, 255]), "").unwrap();
            add_stamp(&mut p, 400.0, 500.0, "APPROVED", [0, 128, 0], 20.0, "").unwrap();
            assert!(add_text_box(&mut p, 72.0, 600.0, "  ", 14.0, [0, 0, 0, 255], None, "").is_err());
        }
        let bytes = doc.save(false).unwrap();
        drop(doc);
        let doc = Document::open(bytes.clone(), "").unwrap();
        let p = doc.page(0).unwrap();
        let infos = list(&p);
        assert_eq!(infos.len(), 10);
        assert!(infos.iter().any(|i| i.kind == "Note" && i.contents.contains("تێبینی")));
        assert!(infos.iter().any(|i| i.kind == "Text box" && i.contents == "Hello\nسڵاو"));
        assert_eq!(infos[0].author, "Tester");
        // Every annotation has an appearance stream in the file.
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("/AP").count(), 10, "each annotation carries /AP");
        // The stamp is visible when rendered (green pixels near its centre).
        let img = p.render(&crate::pdfium::RenderRequest { scale: 1.0, region: None, opts: Default::default() }).unwrap();
        let (u, v) = (400usize, 792 - 500usize);
        let green = (0..20).any(|d| {
            let k = ((v * img.width as usize) + u - 40 + d * 4) * 4;
            img.pixels[k + 1] > 90 && img.pixels[k] < 60
        });
        assert!(green, "stamp not drawn");
    }

    #[test]
    fn move_and_delete() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["x"]]), "").unwrap();
        let mut p = doc.page(0).unwrap();
        add_note(&mut p, 100.0, 100.0, "a", [255, 255, 0, 255], "").unwrap();
        move_by(&mut p, 0, 10.0, 20.0).unwrap();
        let i = &list(&p)[0];
        assert!((i.rect.left - 110.0).abs() < 0.01 && (i.rect.top - 120.0).abs() < 0.01);
        set_contents(&mut p, 0, "b").unwrap();
        assert_eq!(list(&p)[0].contents, "b");
        delete(&mut p, 0).unwrap();
        assert!(list(&p).is_empty());
        // Changing a comment box changes what is drawn on the page too.
        add_text_box(&mut p, 100.0, 500.0, "l", 12.0, [255, 0, 0, 255], Some(BOX_PAPER), "").unwrap();
        let red = |p: &Page<'_>| {
            let img = p.render(&crate::pdfium::RenderRequest { scale: 1.0, region: None, opts: Default::default() }).unwrap();
            img.pixels.as_chunks::<4>().0.iter().filter(|c| c[0] > 200 && c[1] < 160).count()
        };
        let before = red(&p);
        let old = list(&p)[0].rect;
        set_contents(&mut p, 0, "MUCH LONGER TEXT NOW\nand a second line").unwrap();
        let new = &list(&p)[0];
        assert!(new.contents.starts_with("MUCH") && new.rect.width() > old.width() * 3.0 && (new.rect.top - old.top).abs() < 0.1);
        assert!(red(&p) > before + 100, "{before} -> {}", red(&p));
        assert!(set_contents(&mut p, 0, " ").is_err());
    }
}
