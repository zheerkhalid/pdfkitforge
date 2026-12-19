//! Additions to page content: text, images, watermarks, headers and
//! footers, page numbers and Bates numbers, signatures, white-out boxes and
//! cropping.

use super::textdraw::{Align, Style};
use super::{add_text, outline_object, Rgba8, TextStyle};
use crate::pdfium::{Document, PageObject, PdfRect, Rgba};

/// Where on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Spot {
    TopLeft,
    TopCenter,
    TopRight,
    Center,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// A text or image watermark.
#[derive(Clone, Debug, PartialEq)]
pub struct Watermark {
    pub text: String,
    /// When set, the image is used instead of the text.
    pub image: Option<std::path::PathBuf>,
    pub size: f32,
    pub color: [u8; 3],
    /// 0..1
    pub opacity: f32,
    /// Degrees (45 runs corner to corner).
    pub angle: f32,
    pub spot: Spot,
    /// Under the page content instead of over it.
    pub behind: bool,
    /// Image width as a share of the page width.
    pub image_scale: f32,
}

impl Default for Watermark {
    fn default() -> Self {
        Watermark {
            text: "CONFIDENTIAL".into(),
            image: None,
            size: 64.0,
            color: [200, 30, 40],
            opacity: 0.25,
            angle: 45.0,
            spot: Spot::Center,
            behind: false,
            image_scale: 0.5,
        }
    }
}

fn spot_xy(spot: Spot, bbox: PdfRect, w: f32, h: f32, margin: f32) -> (f32, f32) {
    // Returns the bottom-left corner of a w×h box.
    let x = match spot {
        Spot::TopLeft | Spot::BottomLeft => bbox.left + margin,
        Spot::TopRight | Spot::BottomRight => bbox.right - margin - w,
        _ => (bbox.left + bbox.right - w) / 2.0,
    };
    let y = match spot {
        Spot::TopLeft | Spot::TopCenter | Spot::TopRight => bbox.top - margin - h,
        Spot::Center => (bbox.bottom + bbox.top - h) / 2.0,
        _ => bbox.bottom + margin,
    };
    (x, y)
}

fn insert(page: &mut crate::pdfium::Page<'_>, obj: PageObject, behind: bool) {
    if behind {
        page.insert_at(obj, 0);
    } else {
        page.insert(obj);
    }
}

/// Applies a watermark to the given pages.
pub fn watermark(doc: &Document, pages: &[usize], wm: &Watermark) -> Result<(), String> {
    let alpha = (wm.opacity.clamp(0.02, 1.0) * 255.0).round() as u8;
    let image = match &wm.image {
        Some(p) => {
            let (jpeg, rgba, w, h) = super::organize::load_image(p)?;
            let rgba = match rgba {
                Some(r) => r,
                None => {
                    let img = image::load_from_memory(&jpeg).map_err(|e| e.to_string())?.to_rgba8();
                    Rgba { width: w, height: h, pixels: img.into_raw() }
                }
            };
            Some(rgba)
        }
        None => None,
    };
    if image.is_none() && wm.text.trim().is_empty() {
        return Err("Type the watermark text or choose an image.".into());
    }
    for &p in pages {
        let mut page = doc.page(p)?;
        let bbox = page.bbox();
        if let Some(img) = &image {
            // Opacity is baked into the pixels' alpha.
            let mut img = img.clone();
            for px in img.pixels.as_chunks_mut::<4>().0 {
                px[3] = ((px[3] as u32 * alpha as u32) / 255) as u8;
            }
            let w = bbox.width() * wm.image_scale.clamp(0.05, 1.0);
            let h = w * img.height as f32 / img.width.max(1) as f32;
            let (x, y) = spot_xy(wm.spot, bbox, w, h, 36.0);
            let mut obj = doc.new_image(&img)?;
            let (s, c) = wm.angle.to_radians().sin_cos();
            // Rotate about the image centre.
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let m = [w * c, w * s, -h * s, h * c, cx - (w * c - h * s) / 2.0, cy - (w * s + h * c) / 2.0];
            obj.set_matrix(m);
            insert(&mut page, obj, wm.behind);
        } else {
            let o = super::textdraw::layout(&wm.text, wm.size, Style::Bold, Align::Center);
            let (s, c) = wm.angle.to_radians().sin_cos();
            // Rotated box size, to place the centre.
            let rw = (o.width * c).abs() + (o.height * s).abs();
            let rh = (o.width * s).abs() + (o.height * c).abs();
            let (bx, by) = spot_xy(wm.spot, bbox, rw, rh, 36.0);
            let (cx, cy) = (bx + rw / 2.0, by + rh / 2.0);
            // Text block centre at (w/2, -h/2) in its own space.
            let (hx, hy) = (o.width / 2.0, -o.height / 2.0);
            let m = [c, s, -s, c, cx - (hx * c - hy * s), cy - (hx * s + hy * c)];
            if let Some(obj) = outline_object(&o.segs, m, [wm.color[0], wm.color[1], wm.color[2], alpha])? {
                insert(&mut page, obj, wm.behind);
            }
        }
        page.generate_content()?;
    }
    Ok(())
}

/// Header / footer / page numbers / Bates numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Marks {
    /// Texts for the six places (top-left, top-centre, top-right, bottom-left,
    /// bottom-centre, bottom-right). Placeholders: {page} {pages} {date}
    /// {file} {bates}.
    pub texts: [String; 6],
    pub size: f32,
    pub color: [u8; 3],
    pub margin: f32,
    /// First page number shown.
    pub first_number: usize,
    /// Bates: prefix, digits, suffix, start.
    pub bates_prefix: String,
    pub bates_digits: usize,
    pub bates_suffix: String,
    pub bates_start: u64,
    pub file_name: String,
}

impl Default for Marks {
    fn default() -> Self {
        Marks {
            texts: [
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "Page {page} of {pages}".into(),
                String::new(),
            ],
            size: 10.0,
            color: [40, 40, 40],
            margin: 28.0,
            first_number: 1,
            bates_prefix: "ABC".into(),
            bates_digits: 6,
            bates_suffix: String::new(),
            bates_start: 1,
            file_name: String::new(),
        }
    }
}

pub fn today() -> String {
    // SAFETY: plain system call.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

/// The text for one place on one page.
pub fn expand(template: &str, m: &Marks, nth: usize, total: usize, date: &str) -> String {
    let bates = format!(
        "{}{:0width$}{}",
        m.bates_prefix,
        m.bates_start + nth as u64,
        m.bates_suffix,
        width = m.bates_digits.clamp(1, 12)
    );
    template
        .replace("{page}", &(m.first_number + nth).to_string())
        .replace("{pages}", &(m.first_number + total - 1).to_string())
        .replace("{date}", date)
        .replace("{file}", &m.file_name)
        .replace("{bates}", &bates)
}

/// Adds headers and footers to the given pages (in order; numbering
/// counts the chosen pages).
pub fn header_footer(doc: &Document, pages: &[usize], m: &Marks) -> Result<(), String> {
    if m.texts.iter().all(|t| t.trim().is_empty()) {
        return Err("Type at least one header or footer text.".into());
    }
    let date = today();
    let total = pages.len();
    for (nth, &p) in pages.iter().enumerate() {
        let mut page = doc.page(p)?;
        let g = page.geom();
        let bbox = g.bbox;
        for (slot, template) in m.texts.iter().enumerate() {
            if template.trim().is_empty() {
                continue;
            }
            let text = expand(template, m, nth, total, &date);
            let style = TextStyle {
                size: m.size,
                color: [m.color[0], m.color[1], m.color[2], 255],
                style: Style::Regular,
                align: match slot % 3 {
                    0 => Align::Left,
                    1 => Align::Center,
                    _ => Align::Right,
                },
                angle: 0.0,
            };
            let (w, h) = super::measure(&text, &style);
            // Place in display terms so turned pages get upright text.
            let (dw, dh) = (g.width, g.height);
            let du = match slot % 3 {
                0 => m.margin,
                1 => (dw - w) / 2.0,
                _ => dw - m.margin - w,
            };
            let dv = if slot < 3 { m.margin } else { dh - m.margin - h };
            // Top-left corner of the text in display space -> page space, and
            // the text turned against the page rotation.
            let (x, y) = g.to_page(du, dv);
            let angle = g.rotation as f32 * 90.0;
            let style = TextStyle { angle, ..style };
            let _ = bbox;
            add_text(doc, &mut page, &text, x, y, &style, true)?;
        }
        page.generate_content()?;
    }
    Ok(())
}

/// Places an image (photo, logo, signature) in a page rectangle.
pub fn place_image(doc: &Document, page: usize, img: &Rgba, area: PdfRect) -> Result<(), String> {
    let mut p = doc.page(page)?;
    let mut obj = doc.new_image(img)?;
    obj.set_matrix([area.width(), 0.0, 0.0, area.height(), area.left, area.bottom]);
    p.insert(obj);
    p.generate_content()
}

/// Places a JPEG as it is (no re-encoding).
pub fn place_jpeg(doc: &Document, page: usize, jpeg: &[u8], area: PdfRect) -> Result<(), String> {
    let mut p = doc.page(page)?;
    let mut obj = doc.new_jpeg_image(jpeg)?;
    obj.set_matrix([area.width(), 0.0, 0.0, area.height(), area.left, area.bottom]);
    p.insert(obj);
    p.generate_content()
}

/// Draws pen strokes (page space) as page content: hand-drawn signatures.
pub fn place_strokes(doc: &Document, page: usize, strokes: &[Vec<(f32, f32)>], color: Rgba8, width: f32) -> Result<(), String> {
    let mut p = doc.page(page)?;
    let _ = doc;
    for s in strokes.iter().filter(|s| !s.is_empty()) {
        let mut path = PageObject::new_path(s[0].0, s[0].1)?;
        if s.len() == 1 {
            path.line_to(s[0].0 + 0.01, s[0].1);
        }
        for &(x, y) in &s[1..] {
            path.line_to(x, y);
        }
        path.set_draw_mode(0, true);
        path.set_stroke(color, width);
        p.insert(path);
    }
    p.generate_content()
}

/// Adds text as page content (the "Add text" tool).
pub fn place_text(doc: &Document, page: usize, text: &str, x: f32, top: f32, style: &TextStyle) -> Result<PdfRect, String> {
    if text.trim().is_empty() {
        return Err("Type some text first.".into());
    }
    let mut p = doc.page(page)?;
    let r = add_text(doc, &mut p, text, x, top, style, true)?;
    p.generate_content()?;
    Ok(r)
}

/// Covers an area with a filled rectangle (white-out). This only hides
/// what is underneath; use redaction to remove it.
pub fn cover(doc: &Document, page: usize, area: PdfRect, color: [u8; 3]) -> Result<(), String> {
    let mut p = doc.page(page)?;
    let mut r = PageObject::new_rect(area)?;
    r.set_draw_mode(1, false);
    r.set_fill([color[0], color[1], color[2], 255]);
    p.insert(r);
    p.generate_content()
}

/// Sets the visible area of pages. `area` is in page space of the first
/// page; with `same_margins`, every page is cut by the same margins instead.
pub fn crop(doc: &Document, pages: &[usize], margins: [f32; 4]) -> Result<(), String> {
    // margins: left, bottom, right, top (points, relative to the current box)
    for &p in pages {
        let mut page = doc.page(p)?;
        let b = page.bbox();
        let r = PdfRect::new(b.left + margins[0], b.bottom + margins[1], b.right - margins[2], b.top - margins[3]);
        if r.width() < 10.0 || r.height() < 10.0 {
            return Err(format!("The margins leave nothing of page {}.", p + 1));
        }
        page.set_crop_box(r);
    }
    Ok(())
}

/// Crops to an exact page rectangle.
pub fn crop_to(doc: &Document, pages: &[usize], area: PdfRect) -> Result<(), String> {
    if area.width() < 10.0 || area.height() < 10.0 {
        return Err("The crop area is too small.".into());
    }
    for &p in pages {
        let mut page = doc.page(p)?;
        let mb = page.media_box().unwrap_or(page.bbox());
        let r = PdfRect::new(area.left.max(mb.left), area.bottom.max(mb.bottom), area.right.min(mb.right), area.top.min(mb.top));
        page.set_crop_box(r);
    }
    Ok(())
}

/// Finds the area of a page that has content (for "trim white margins").
pub fn content_area(doc: &Document, page: usize) -> Result<PdfRect, String> {
    let p = doc.page(page)?;
    let g = p.geom();
    let scale = 0.5;
    let img = p.render(&crate::pdfium::RenderRequest { scale, region: None, opts: Default::default() })?;
    let (w, h) = (img.width as usize, img.height as usize);
    let dark = |x: usize, y: usize| {
        let k = (y * w + x) * 4;
        img.pixels[k] < 245 || img.pixels[k + 1] < 245 || img.pixels[k + 2] < 245
    };
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if dark(x, y) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return Ok(g.bbox);
    }
    let pad = 6.0;
    let d = [
        (x0 as f32 / scale - pad).max(0.0),
        (y0 as f32 / scale - pad).max(0.0),
        ((x1 + 1) as f32 / scale + pad).min(g.width),
        ((y1 + 1) as f32 / scale + pad).min(g.height),
    ];
    Ok(g.rect_to_page(d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, page_text, text_pdf};
    use crate::pdfium::lock;

    #[test]
    fn header_footer_and_bates() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["One"], &["Two"], &["Three"]]), "").unwrap();
        let m = Marks {
            texts: [
                "{file}".into(),
                String::new(),
                "{bates}".into(),
                String::new(),
                "لاپەڕە {page} لە {pages}".into(),
                String::new(),
            ],
            file_name: "report.pdf".into(),
            bates_start: 42,
            ..Default::default()
        };
        header_footer(&doc, &[0, 1, 2], &m).unwrap();
        let bytes = doc.save(false).unwrap();
        let d = Document::open(bytes, "").unwrap();
        let t = page_text(&d, 1);
        assert!(t.contains("ABC000043"), "{t}");
        assert!(t.contains("لاپەڕە 2 لە 3"), "{t:?}");
        assert!(t.contains("report.pdf"));
        assert_eq!(expand("{page}/{pages}", &Marks { first_number: 5, ..Default::default() }, 0, 3, ""), "5/7");
    }

    #[test]
    fn watermark_text_and_image() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["Body"]]), "").unwrap();
        watermark(&doc, &[0], &Watermark::default()).unwrap();
        let dir = std::env::temp_dir().join(format!("pkf-wm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("logo.png");
        image::RgbaImage::from_pixel(50, 20, image::Rgba([0, 0, 255, 255])).save(&png).unwrap();
        watermark(&doc, &[0], &Watermark { image: Some(png), behind: true, ..Default::default() }).unwrap();
        let img = doc.page(0).unwrap().render(&crate::pdfium::RenderRequest { scale: 0.25, region: None, opts: Default::default() }).unwrap();
        // Reddish tint somewhere in the middle (translucent watermark).
        let reddish = img.pixels.chunks(4).filter(|p| p[0] > 200 && p[1] < 230 && p[1] > 120).count();
        assert!(reddish > 50, "{reddish}");
        assert!(all_text(&doc.save(false).unwrap()).contains("Body"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crop_and_trim() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["Top left text"]]), "").unwrap();
        let area = content_area(&doc, 0).unwrap();
        assert!(area.left > 50.0 && area.left < 80.0 && area.top > 740.0, "{area:?}");
        crop(&doc, &[0], [10.0, 10.0, 10.0, 10.0]).unwrap();
        assert_eq!(doc.page(0).unwrap().bbox(), PdfRect::new(10.0, 10.0, 602.0, 782.0));
        assert!(crop(&doc, &[0], [300.0, 0.0, 300.0, 0.0]).is_err());
        crop_to(&doc, &[0], area).unwrap();
        let (w, _) = doc.page_size(0).unwrap();
        assert!(w < 400.0);
    }

    #[test]
    fn signature_strokes_and_text() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["Sign below"]]), "").unwrap();
        place_strokes(&doc, 0, &[vec![(100.0, 100.0), (150.0, 130.0), (200.0, 90.0)]], [0, 0, 128, 255], 2.0).unwrap();
        let r = place_text(&doc, 0, "ژیر خالید", 100.0, 80.0, &TextStyle { style: Style::Script, size: 22.0, ..Default::default() }).unwrap();
        assert!(r.width() > 20.0);
        cover(&doc, 0, PdfRect::new(70.0, 730.0, 120.0, 760.0), [255, 255, 255]).unwrap();
        let t = all_text(&doc.save(false).unwrap());
        assert!(t.contains("ژیر خالید"));
    }
}
