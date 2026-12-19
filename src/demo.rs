//! Invented documents for the demo mode, screenshots and tests. Nothing on
//! the PC is read: every file is made here, in a temporary folder.

use crate::pdf::textdraw::{Align, Style};
use crate::pdf::{self, add_text, TextStyle};
use crate::pdfium::{Document, PageObject, PdfRect};
use std::path::{Path, PathBuf};

/// A tiny raw-PDF builder for files whose structure matters (forms).
struct Raw {
    objs: Vec<String>,
}

impl Raw {
    fn new() -> Raw {
        Raw { objs: Vec::new() }
    }
    fn reserve(&mut self) -> usize {
        self.objs.push(String::new());
        self.objs.len()
    }
    fn set(&mut self, id: usize, body: String) {
        self.objs[id - 1] = body;
    }
    fn add(&mut self, body: String) -> usize {
        self.objs.push(body);
        self.objs.len()
    }
    fn stream(&mut self, dict: &str, data: &str) -> usize {
        self.add(format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len()))
    }
    fn finish(self, root: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

fn pdf_str(s: &str) -> String {
    if s.is_ascii() {
        format!("({})", s.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)"))
    } else {
        let mut h = String::from("<FEFF");
        for u in s.encode_utf16() {
            h.push_str(&format!("{u:04X}"));
        }
        h.push('>');
        h
    }
}

/// An application form with a text field, a check box, a combo box and a
/// multi-line field. `labels`: the labels of the first and last fields.
pub fn form_pdf_bytes(title: &str, labels: &[&str]) -> Vec<u8> {
    let first = labels.first().copied().unwrap_or("Full name");
    let last = labels.get(1).copied().unwrap_or("Notes");
    let mut r = Raw::new();
    let catalog = r.reserve();
    let pages = r.reserve();
    let page = r.reserve();
    let helv = r.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
    let bold = r.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".into());
    let zadb = r.add("<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>".into());
    let content = format!(
        "0.11 0.21 0.34 rg 0 742 612 50 re f\n\
         BT /F2 22 Tf 1 1 1 rg 40 758 Td {title} Tj ET\n\
         BT /F1 12 Tf 0.2 0.2 0.2 rg 40 700 Td {first} Tj ET\n\
         BT /F1 12 Tf 40 640 Td (I agree to the terms) Tj ET\n\
         BT /F1 12 Tf 40 590 Td (Country) Tj ET\n\
         BT /F1 12 Tf 40 530 Td {last} Tj ET\n\
         0.75 0.78 0.82 RG 0.8 w 150 690 300 24 re S 150 633 16 16 re S 150 580 200 24 re S 150 420 400 120 re S\n",
        title = pdf_str(title),
        first = pdf_str(first),
        last = pdf_str(last),
    );
    let contents = r.stream("", &content);
    let yes = r.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Resources << /Font << /ZaDb 6 0 R >> >>",
        "0 g BT /ZaDb 12 Tf 2.5 3.5 Td (4) Tj ET",
    );
    let off = r.stream("/Type /XObject /Subtype /Form /BBox [0 0 16 16]", "");
    let da = "(/Helv 12 Tf 0 g)";
    let name = r.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (full_name) /TU {tu} /V () /Rect [150 690 450 714] /F 4 /P {page} 0 R /DA {da} /MK << /BC [0.6 0.6 0.6] >> >>",
        tu = pdf_str(first)
    ));
    let agree = r.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (agree) /V /Off /AS /Off /Rect [150 633 166 649] /F 4 /P {page} 0 R /DA (/ZaDb 0 Tf 0 g) /MK << /CA (4) /BC [0.4 0.4 0.4] >> /AP << /N << /Yes {yes} 0 R /Off {off} 0 R >> >> >>"
    ));
    let country = r.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Ch /Ff 131072 /T (country) /Opt [(Iraq) (Germany) (Norway)] /V (Iraq) /Rect [150 580 350 604] /F 4 /P {page} 0 R /DA {da} /MK << /BC [0.6 0.6 0.6] >> >>"
    ));
    let notes = r.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /Ff 4096 /T (notes) /TU {tu} /V () /Rect [150 420 550 540] /F 4 /P {page} 0 R /DA (/Helv 11 Tf 0 g) >>",
        tu = pdf_str(last)
    ));
    r.set(
        page,
        format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {helv} 0 R /F2 {bold} 0 R >> >> /Contents {contents} 0 R /Annots [{name} 0 R {agree} 0 R {country} 0 R {notes} 0 R] >>"
        ),
    );
    r.set(pages, format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"));
    r.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {pages} 0 R /AcroForm << /Fields [{name} 0 R {agree} 0 R {country} 0 R {notes} 0 R] /DR << /Font << /Helv {helv} 0 R /ZaDb {zadb} 0 R >> >> /DA (/Helv 0 Tf 0 g) /NeedAppearances true >> >>"
        ),
    );
    debug_assert_eq!(zadb, 6);
    r.finish(catalog)
}

fn rect(page: &mut crate::pdfium::Page<'_>, r: PdfRect, color: [u8; 4]) -> Result<(), String> {
    let mut o = PageObject::new_rect(r)?;
    o.set_draw_mode(1, false);
    o.set_fill(color);
    page.insert(o);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn text(doc: &Document, page: &mut crate::pdfium::Page<'_>, s: &str, x: f32, top: f32, size: f32, bold: bool, color: [u8; 4], align: Align) -> Result<PdfRect, String> {
    let st = TextStyle {
        size,
        color,
        style: if bold { Style::Bold } else { Style::Regular },
        align,
        angle: 0.0,
    };
    add_text(doc, page, s, x, top, &st, true)
}

const NAVY: [u8; 4] = [0x1d, 0x35, 0x57, 255];
const RED: [u8; 4] = [0xe6, 0x39, 0x46, 255];
const INK: [u8; 4] = [0x2b, 0x2f, 0x36, 255];
const GREY: [u8; 4] = [0x6b, 0x72, 0x80, 255];

const PARAGRAPHS: [&str; 6] = [
    "Northwind Lighting closed the year with record orders from\nhospitals and schools. Revenue grew 18 percent while the\nshare of returning customers rose to 64 percent.",
    "The new warehouse in Erbil cut delivery times to two days for\nmost of the region. Stock levels were kept lower than last year\nwithout a single week of shortages.",
    "Energy use per unit fell by a quarter after the switch to the\nrecycled aluminium housings. The team plans a second line for\nthe outdoor range in the spring.",
    "Customer support answered 9,400 requests, half of them in\nKurdish or Arabic. The average first reply time is now under\nthree hours, down from nine.",
    "Next year the focus is on the export market: two distributors\nhave signed letters of intent and a third is in talks.\nThe board approved the budget in November.",
    "All figures in this report are invented for the PDFKitForge\ndemo. Any resemblance to a real company is a coincidence.",
];

/// A six-page report with a cover, a chart, text and bookmarks.
pub fn report_pdf() -> Result<Vec<u8>, String> {
    let mut doc = Document::new()?;
    let (w, h) = pdf::A4;
    for i in 0..6 {
        doc.new_page(i, w, h)?;
    }
    // Cover.
    {
        let mut p = doc.page(0)?;
        rect(&mut p, PdfRect::new(0.0, h - 330.0, w, h), NAVY)?;
        rect(&mut p, PdfRect::new(0.0, h - 336.0, w, h - 330.0), RED)?;
        text(&doc, &mut p, "Annual Report 2026", 56.0, h - 150.0, 40.0, true, [255, 255, 255, 255], Align::Left)?;
        text(&doc, &mut p, "Northwind Lighting Ltd.", 58.0, h - 205.0, 18.0, false, [220, 228, 240, 255], Align::Left)?;
        text(&doc, &mut p, "Growth, delivery and the year ahead", 56.0, h - 420.0, 20.0, true, INK, Align::Left)?;
        text(&doc, &mut p, PARAGRAPHS[0], 56.0, h - 460.0, 12.5, false, INK, Align::Left)?;
        text(&doc, &mut p, "Invented company · demo document", 56.0, 60.0, 10.0, false, GREY, Align::Left)?;
        p.generate_content()?;
    }
    // Chart page.
    {
        let mut p = doc.page(1)?;
        text(&doc, &mut p, "1. Orders by quarter", 56.0, h - 70.0, 22.0, true, NAVY, Align::Left)?;
        let vals = [42.0, 55.0, 61.0, 78.0];
        for (i, v) in vals.iter().enumerate() {
            let x = 90.0 + i as f32 * 110.0;
            rect(&mut p, PdfRect::new(x, 420.0, x + 70.0, 420.0 + v * 3.6), if i == 3 { RED } else { NAVY })?;
            text(&doc, &mut p, &format!("Q{}", i + 1), x + 22.0, 410.0, 12.0, true, GREY, Align::Left)?;
            text(&doc, &mut p, &format!("{v:.0}k"), x + 18.0, 420.0 + v * 3.6 + 22.0, 12.0, false, INK, Align::Left)?;
        }
        text(&doc, &mut p, PARAGRAPHS[1], 56.0, 360.0, 12.5, false, INK, Align::Left)?;
        p.generate_content()?;
    }
    for (i, (title, para)) in [
        ("2. Operations", PARAGRAPHS[2]),
        ("3. Customers", PARAGRAPHS[3]),
        ("4. Outlook", PARAGRAPHS[4]),
        ("Notes", PARAGRAPHS[5]),
    ]
    .iter()
    .enumerate()
    {
        let mut p = doc.page(i + 2)?;
        text(&doc, &mut p, title, 56.0, h - 70.0, 22.0, true, NAVY, Align::Left)?;
        text(&doc, &mut p, para, 56.0, h - 120.0, 12.5, false, INK, Align::Left)?;
        text(&doc, &mut p, PARAGRAPHS[(i + 1) % 5], 56.0, h - 220.0, 12.5, false, INK, Align::Left)?;
        text(&doc, &mut p, &format!("Annual Report 2026 · page {}", i + 3), 56.0, 50.0, 9.0, false, GREY, Align::Left)?;
        p.generate_content()?;
    }
    let bytes = doc.save(false)?;
    pdf::lowlevel::add_outline(
        &bytes,
        &[
            ("Cover".into(), 0),
            ("1. Orders by quarter".into(), 1),
            ("2. Operations".into(), 2),
            ("3. Customers".into(), 3),
            ("4. Outlook".into(), 4),
            ("Notes".into(), 5),
        ],
    )
}

/// A two-page Kurdish (Sorani) letter with an Arabic paragraph.
pub fn kurdish_pdf() -> Result<Vec<u8>, String> {
    let mut doc = Document::new()?;
    let (w, h) = pdf::A4;
    doc.new_page(0, w, h)?;
    doc.new_page(1, w, h)?;
    {
        let mut p = doc.page(0)?;
        rect(&mut p, PdfRect::new(0.0, h - 120.0, w, h), RED)?;
        text(&doc, &mut p, "ڕاپۆرتی ساڵانەی ٢٠٢٦", w - 56.0 - crate::pdf::measure("ڕاپۆرتی ساڵانەی ٢٠٢٦", &TextStyle { size: 30.0, style: Style::Bold, ..Default::default() }).0, h - 40.0, 30.0, true, [255, 255, 255, 255], Align::Right)?;
        let body = "ئەم ڕاپۆرتە کورتەیەکی کاری ساڵی ڕابردووە.\nفرۆشتن بە ڕێژەی ١٨٪ زیادی کرد و\nکۆگای نوێ لە هەولێر کاتی گەیاندنی کورت کردەوە.";
        let st = TextStyle { size: 15.0, color: INK, style: Style::Regular, align: Align::Right, angle: 0.0 };
        let (bw, _) = crate::pdf::measure(body, &st);
        add_text(&doc, &mut p, body, w - 56.0 - bw, h - 170.0, &st, true)?;
        let ar = "هذا التقرير من وثائق العرض التوضيحي فقط.";
        let (aw, _) = crate::pdf::measure(ar, &st);
        add_text(&doc, &mut p, ar, w - 56.0 - aw, h - 290.0, &st, true)?;
        text(&doc, &mut p, "Demo document in Sorani Kurdish and Arabic", 56.0, 60.0, 10.0, false, GREY, Align::Left)?;
        p.generate_content()?;
    }
    {
        let mut p = doc.page(1)?;
        let st = TextStyle { size: 15.0, color: INK, style: Style::Regular, align: Align::Right, angle: 0.0 };
        let body = "خاڵەکانی ساڵی داهاتوو:\n١. کردنەوەی بازاڕی دەرەوە\n٢. هێڵێکی نوێی بەرهەمهێنان\n٣. پشتگیری خێراتر بۆ کڕیاران";
        let (bw, _) = crate::pdf::measure(body, &st);
        add_text(&doc, &mut p, body, w - 56.0 - bw, h - 80.0, &st, true)?;
        p.generate_content()?;
    }
    doc.save(false)
}

/// An invoice with a table.
pub fn invoice_pdf() -> Result<Vec<u8>, String> {
    let mut doc = Document::new()?;
    let (w, h) = pdf::A4;
    doc.new_page(0, w, h)?;
    let mut p = doc.page(0)?;
    text(&doc, &mut p, "INVOICE", 56.0, h - 60.0, 30.0, true, NAVY, Align::Left)?;
    text(&doc, &mut p, "INV-2041 · 5 December 2026", 56.0, h - 100.0, 12.0, false, GREY, Align::Left)?;
    text(&doc, &mut p, "Bill to:\nBlue Harbour Cafe\n12 Garden Street\nSulaymaniyah", 56.0, h - 140.0, 12.0, false, INK, Align::Left)?;
    text(&doc, &mut p, "Account: 4111-2222-3333-4444", 330.0, h - 140.0, 12.0, false, INK, Align::Left)?;
    rect(&mut p, PdfRect::new(56.0, h - 262.0, w - 56.0, h - 240.0), NAVY)?;
    let cols = [60.0, 330.0, 400.0, 470.0];
    for (c, label) in cols.iter().zip(["Item", "Qty", "Price", "Total"]) {
        text(&doc, &mut p, label, *c, h - 244.0, 11.0, true, [255, 255, 255, 255], Align::Left)?;
    }
    let rows = [
        ("Pendant lamp, brass", 4, 85.0),
        ("Wall light, matt black", 10, 32.5),
        ("LED strip 5 m", 6, 19.9),
        ("Installation (hours)", 8, 25.0),
    ];
    let mut total = 0.0;
    for (i, (item, q, price)) in rows.iter().enumerate() {
        let y = h - 270.0 - i as f32 * 24.0;
        if i % 2 == 1 {
            rect(&mut p, PdfRect::new(56.0, y - 18.0, w - 56.0, y + 4.0), [0xee, 0xf1, 0xf6, 255])?;
        }
        let t = *q as f64 * price;
        total += t;
        for (c, s) in cols.iter().zip([item.to_string(), q.to_string(), format!("{price:.2}"), format!("{t:.2}")]) {
            text(&doc, &mut p, &s, *c, y, 11.0, false, INK, Align::Left)?;
        }
    }
    text(&doc, &mut p, &format!("Total due: USD {total:.2}"), 330.0, h - 390.0, 14.0, true, RED, Align::Left)?;
    text(&doc, &mut p, "Signature:", 56.0, 160.0, 11.0, false, GREY, Align::Left)?;
    p.generate_content()?;
    drop(p);
    doc.save(false)
}

/// A revised copy of the report, for the compare demo: two figures
/// changed (the old words are truly removed) and a sentence added.
pub fn report_v2_pdf() -> Result<Vec<u8>, String> {
    let original = report_pdf()?;
    let changes = [(0usize, "18 percent", "21 percent"), (1, "two days", "one day")];
    let mut marks = Vec::new();
    {
        let d = Document::open(original.clone(), "").map_err(|e| e.to_string())?;
        for (page, old, _) in changes {
            let pg = d.page(page)?;
            let tp = pg.text()?;
            let chars = tp.chars();
            let opts = pdf::search::Options::default();
            let prep = pdf::search::prepare(&chars, &opts);
            let (a, b) = *pdf::search::find(&prep, old, &opts).first().ok_or("demo text missing")?;
            let r = pdf::search::rects(&chars, a, b).into_iter().reduce(|x, y| x.union(&y)).ok_or("demo text missing")?;
            let r = PdfRect::new(r.left - 1.0, r.bottom - 1.0, r.right + 2.5, r.top + 1.0);
            marks.push((page, r));
        }
    }
    let (bytes, _) = pdf::redact::redact(original, "", &marks, None)?;
    let d = Document::open(bytes, "").map_err(|e| e.to_string())?;
    let style = TextStyle { size: 12.5, color: INK, ..Default::default() };
    for ((page, r), (_, _, new)) in marks.iter().zip(changes) {
        let mut p = d.page(*page)?;
        add_text(&d, &mut p, new, r.left, r.top + 1.5, &style, true)?;
        p.generate_content()?;
    }
    {
        let mut p = d.page(4)?;
        add_text(&d, &mut p, "A fourth distributor joined in December.", 56.0, 480.0, &style, true)?;
        p.generate_content()?;
    }
    d.save(false)
}

/// Writes the demo files into a fresh temporary folder and returns their paths.
pub fn write_demo_files() -> Result<Vec<PathBuf>, String> {
    let _g = crate::pdfium::lock();
    let dir = std::env::temp_dir().join(format!("PDFKitForge-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("Annual Report 2026.pdf", report_pdf()?),
        ("ڕاپۆرتی ساڵانە.pdf", kurdish_pdf()?),
        ("Invoice INV-2041.pdf", invoice_pdf()?),
        ("Application form.pdf", form_pdf_bytes("Application form", &["Full name", "Notes"])),
        ("Annual Report 2026 (revised).pdf", report_v2_pdf()?),
    ];
    let mut out = Vec::new();
    for (name, bytes) in files {
        let p = dir.join(name);
        std::fs::write(&p, bytes).map_err(|e| e.to_string())?;
        out.push(p);
    }
    Ok(out)
}

/// Removes demo folders left by earlier runs.
pub fn clean_old(except: &Path) {
    if let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("PDFKitForge-demo-") && p != except {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::all_text;
    use crate::pdfium::lock;

    /// The compare demo: the old words are gone from the revised report,
    /// with no leftover letters next to the new ones ("one days").
    #[test]
    fn revised_report_has_no_leftover_letters() {
        let _g = lock();
        let find = |bytes: &[u8], page: usize, word: &str| -> Option<PdfRect> {
            let d = Document::open(bytes.to_vec(), "").unwrap();
            let pg = d.page(page).unwrap();
            let chars = pg.text().unwrap().chars();
            let opts = pdf::search::Options::default();
            let prep = pdf::search::prepare(&chars, &opts);
            let (a, b) = *pdf::search::find(&prep, word, &opts).first()?;
            pdf::search::rects(&chars, a, b).into_iter().reduce(|x, y| x.union(&y))
        };
        let old = report_pdf().unwrap();
        let new = report_v2_pdf().unwrap();
        let doc = Document::open(new.clone(), "").unwrap();
        let p0 = crate::pdf::testutil::page_text(&doc, 0);
        let p1 = crate::pdf::testutil::page_text(&doc, 1);
        drop(doc);
        assert!(!p0.contains("18 percent") && p0.contains("21 percent"), "{p0}");
        assert!(!p1.contains("two days") && p1.contains("one day"), "{p1}");
        for (page, gone, added) in [(1usize, "two days", "one day"), (0, "18 percent", "21 percent")] {
            let was = find(&old, page, gone).unwrap();
            let now = find(&new, page, added).unwrap();
            let d = Document::open(new.clone(), "").unwrap();
            let pg = d.page(page).unwrap();
            let scale = 3.0;
            let img = pg.render(&crate::pdfium::RenderRequest { scale, region: None, opts: Default::default() }).unwrap();
            let h = pg.height();
            // Where the old words were, right of the new ones: blank.
            let (x0, x1) = (now.right + 1.5, was.right + 2.0);
            let (y0, y1) = (was.bottom + 0.5, was.top - 0.5);
            let mut ink = 0;
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let (px, py) = ((x * scale) as u32, ((h - y) * scale) as u32);
                    let k = ((py * img.width + px) * 4) as usize;
                    if img.pixels[k..k + 3].iter().any(|&c| c < 200) {
                        ink += 1;
                    }
                    x += 1.0 / scale;
                }
                y += 1.0 / scale;
            }
            assert_eq!(ink, 0, "letters of \"{gone}\" are still drawn after \"{added}\"");
        }
    }

    #[test]
    fn demo_documents_build() {
        let _g = lock();
        let r = report_pdf().unwrap();
        let d = Document::open(r.clone(), "").unwrap();
        assert_eq!(d.page_count(), 6);
        assert_eq!(d.outline(100).len(), 6);
        assert!(all_text(&r).contains("Annual Report 2026"));
        let k = kurdish_pdf().unwrap();
        assert!(all_text(&k).contains("ڕاپۆرتی ساڵانەی ٢٠٢٦"), "{}", all_text(&k));
        let i = invoice_pdf().unwrap();
        assert!(all_text(&i).contains("4111-2222-3333-4444"));
        let v2 = all_text(&report_v2_pdf().unwrap());
        assert!(v2.contains("21 percent") && !v2.contains("18 percent"), "{v2}");
    }
}
