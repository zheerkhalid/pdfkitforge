//! OCR for scanned pages with the text recognition built into Windows
//! (Windows.Media.Ocr). The recognised words are laid over the page as
//! invisible text, so the scan looks the same but can be searched, selected
//! and copied.
//!
//! Windows recognises the languages whose OCR packs are installed
//! (Settings > Time & language > Language & region > a language > Language
//! options > Optical character recognition). Arabic has a pack; Kurdish
//! (Sorani) does not, so Kurdish scans cannot be recognised by Windows.

use super::textdraw;
use crate::pdfium::{Document, Font, RenderOpts, RenderRequest, Rgba};
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

/// A recognised word in image pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// x, y, width, height (pixels, y down).
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub words: Vec<Word>,
    pub text: String,
}

fn init_winrt() {
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    // SAFETY: initialises WinRT for this thread; a second call just reports
    // that it is already initialised.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

/// Installed OCR languages: (BCP-47 tag, display name).
pub fn languages() -> Vec<(String, String)> {
    init_winrt();
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else { return Vec::new() };
    let mut out = Vec::new();
    for lang in list {
        let tag = lang.LanguageTag().map(|s| s.to_string()).unwrap_or_default();
        let name = lang.DisplayName().map(|s| s.to_string()).unwrap_or_else(|_| tag.clone());
        if !tag.is_empty() {
            out.push((tag, name));
        }
    }
    out
}

/// The largest image side the engine accepts.
pub fn max_dimension() -> u32 {
    init_winrt();
    OcrEngine::MaxImageDimension().unwrap_or(2600)
}

fn engine(lang: Option<&str>) -> Result<OcrEngine, String> {
    init_winrt();
    match lang {
        Some(tag) if !tag.is_empty() => {
            let l = Language::CreateLanguage(&HSTRING::from(tag)).map_err(|e| e.to_string())?;
            if !OcrEngine::IsLanguageSupported(&l).unwrap_or(false) {
                return Err(format!(
                    "Windows has no text recognition for \"{tag}\". Add its OCR pack in Settings > Time & language > Language & region."
                ));
            }
            OcrEngine::TryCreateFromLanguage(&l).map_err(|e| e.to_string())
        }
        _ => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
            "Windows has no text recognition for your languages. Add an OCR pack in Settings > Time & language > Language & region.".to_string()
        }),
    }
}

/// Recognises the text of an image.
pub fn recognize(img: &Rgba, lang: Option<&str>) -> Result<Vec<Line>, String> {
    let eng = engine(lang)?;
    let mut bgra = img.pixels.clone();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let run = || -> windows::core::Result<Vec<Line>> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let buffer = writer.DetachBuffer()?;
        let bmp = SoftwareBitmap::CreateWithAlpha(BitmapPixelFormat::Bgra8, img.width as i32, img.height as i32, BitmapAlphaMode::Premultiplied)?;
        bmp.CopyFromBuffer(&buffer)?;
        let result = eng.RecognizeAsync(&bmp)?.get()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let mut words = Vec::new();
            for w in line.Words()? {
                let r = w.BoundingRect()?;
                words.push(Word { text: w.Text()?.to_string(), rect: [r.X, r.Y, r.Width, r.Height] });
            }
            lines.push(Line { text: line.Text()?.to_string(), words });
        }
        Ok(lines)
    };
    run().map_err(|e| format!("Text recognition failed: {e}"))
}

/// Whether a page already has a real text layer.
pub fn has_text(doc: &Document, page: usize) -> bool {
    doc.page(page)
        .ok()
        .and_then(|p| p.text().ok().map(|t| t.text().chars().filter(|c| c.is_alphanumeric()).count() > 20))
        .unwrap_or(false)
}

/// Fonts for the invisible text, loaded once per document.
#[derive(Default)]
pub struct Fonts {
    latin: Option<Font>,
    other: Option<Font>,
    canon: Option<std::sync::Arc<textdraw::SearchFont>>,
}

/// Recognises one page and adds invisible text. Returns the number of words.
pub fn ocr_page(doc: &Document, page: usize, lang: Option<&str>, fonts: &mut Fonts) -> Result<usize, String> {
    let (img, geom, scale) = {
        let p = doc.page(page)?;
        let g = p.geom();
        // About 300 dpi, within the engine's limit.
        let max = max_dimension() as f32;
        let scale = (300.0f32 / 72.0).min(max / g.width.max(g.height).max(1.0));
        let img = p.render(&RenderRequest { scale, region: None, opts: RenderOpts { annotations: false, printing: true, grayscale: false } })?;
        (img, g, scale)
    };
    let lines = recognize(&img, lang)?;
    let mut p = doc.page(page)?;
    let mut count = 0;
    for line in &lines {
        for w in &line.words {
            if w.text.trim().is_empty() {
                continue;
            }
            let [x, y, ww, hh] = w.rect;
            let (u0, v1) = (x / scale, (y + hh) / scale);
            let (wpt, hpt) = (ww / scale, hh / scale);
            let origin = geom.to_page(u0, v1 - hpt * 0.18);
            let right = geom.to_page(u0 + 1.0, v1 - hpt * 0.18);
            let up = geom.to_page(u0, v1 - hpt * 0.18 - 1.0);
            let dir = (right.0 - origin.0, right.1 - origin.1);
            let upv = (up.0 - origin.0, up.1 - origin.1);
            let ansi = textdraw::is_win_ansi(&w.text);
            let slot = if ansi { &mut fonts.latin } else { &mut fonts.other };
            if slot.is_none() {
                *slot = if ansi {
                    doc.standard_font("Helvetica")
                } else {
                    let sf = textdraw::search_font_for(&w.text);
                    fonts.canon = sf.clone();
                    sf.and_then(|f| doc.load_font(&f.data, true))
                };
            }
            let Some(font) = slot.as_ref() else { continue };
            let size = (hpt * 0.82).max(1.0);
            let shown = textdraw::visual_order(&w.text);
            let shown = match (&fonts.canon, ansi) {
                (Some(f), false) => f.canonical(&shown),
                _ => shown,
            };
            let mut obj = doc.new_text(font, size, &shown)?;
            obj.set_text_render_mode(crate::pdfium::ffi::TEXT_RENDER_INVISIBLE);
            let natural = obj.bounds().map(|b| b.width()).unwrap_or(0.0);
            let sx = if natural > 0.1 { wpt / natural } else { 1.0 };
            obj.set_matrix([dir.0 * sx, dir.1 * sx, upv.0, upv.1, origin.0, origin.1]);
            p.insert(obj);
            count += 1;
        }
    }
    p.generate_content()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::lock;

    /// Builds a "scan": text rendered to an image, placed as the only content.
    fn scanned_pdf() -> Vec<u8> {
        let src = crate::pdf::testutil::text_pdf(&[&["Invoice number 2041", "Total due 380 dollars"]]);
        let doc = Document::open(src, "").unwrap();
        let img = doc.page(0).unwrap().render(&RenderRequest { scale: 3.0, region: None, opts: Default::default() }).unwrap();
        let mut out = Document::new().unwrap();
        out.new_page(0, 612.0, 792.0).unwrap();
        {
            let mut obj = out.new_image(&img).unwrap();
            obj.set_matrix([612.0, 0.0, 0.0, 792.0, 0.0, 0.0]);
            let mut p = out.page(0).unwrap();
            p.insert(obj);
            p.generate_content().unwrap();
        }
        out.save(false).unwrap()
    }

    #[test]
    fn scan_becomes_searchable_when_english_ocr_exists() {
        let langs = languages();
        if !langs.iter().any(|(t, _)| t.starts_with("en")) {
            eprintln!("No English OCR pack installed; skipping.");
            return;
        }
        let _g = lock();
        let doc = Document::open(scanned_pdf(), "").unwrap();
        assert!(!has_text(&doc, 0));
        let mut fonts = Fonts::default();
        let n = ocr_page(&doc, 0, Some("en-US"), &mut fonts).unwrap();
        assert!(n >= 6, "{n} words");
        let text = doc.page(0).unwrap().text().unwrap().text();
        assert!(text.contains("Invoice") && text.contains("2041"), "{text}");
        // The page looks the same: the text is invisible.
        drop(fonts);
        let bytes = doc.save(false).unwrap();
        assert!(crate::pdf::testutil::all_text(&bytes).contains("380"));
    }

    #[test]
    fn unknown_language_is_explained() {
        let e = engine(Some("ckb")).err().unwrap_or_default();
        // Kurdish has no Windows OCR pack (unless Microsoft adds one).
        if !e.is_empty() {
            assert!(e.contains("OCR pack") || e.contains("recognition"), "{e}");
        }
    }
}
