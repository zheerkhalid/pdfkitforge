//! `--selftest`: builds invented documents in memory (and a temporary folder
//! that is deleted afterwards) and runs every main feature on them, plus a
//! round of damaged files. No other file on this PC is read or changed.

use crate::pdf::{self, compress, forms, organize, redact, search, security, stamp};
use crate::pdfium::{self, Document, OpenError};

fn all(n: usize) -> Vec<usize> {
    (0..n).collect()
}

fn text_of(doc: &Document, page: usize) -> Result<String, String> {
    pdf::convert::to_text(doc, &[page])
}

/// Runs the checks; `log` gets one line per check. True when all passed.
pub fn run(mut log: impl FnMut(String)) -> bool {
    if let Err(e) = pdfium::available() {
        log(format!("FAIL PDF engine: {e}"));
        return false;
    }
    let _g = pdfium::lock();
    let mut ok = true;
    let mut check = |name: &str, r: Result<String, String>| match r {
        Ok(m) => log(format!("ok   {name}: {m}")),
        Err(e) => {
            ok = false;
            log(format!("FAIL {name}: {e}"));
        }
    };

    let report = crate::demo::report_pdf();
    let kurdish = crate::demo::kurdish_pdf();
    let form = crate::demo::form_pdf_bytes("Application form", &["Full name", "I agree", "Country", "Notes"]);
    let (Ok(report), Ok(kurdish)) = (report, kurdish) else {
        check("demo documents", Err("could not be made".into()));
        return false;
    };

    check("open and read", (|| {
        let d = Document::open(report.clone(), "").map_err(|e| e.to_string())?;
        let t = text_of(&d, 0)?;
        if !t.contains("Annual Report") {
            return Err("title text missing".into());
        }
        Ok(format!("{} pages, outline {} entries", d.page_count(), d.outline(100).len()))
    })());

    check("Kurdish search", (|| {
        let d = Document::open(kurdish.clone(), "").map_err(|e| e.to_string())?;
        let page = d.page(0)?;
        let tp = page.text()?;
        let chars = tp.chars();
        let opts = search::Options::default();
        let prep = search::prepare(&chars, &opts);
        // Arabic yeh and kaf must find the Kurdish letters.
        let hits = search::find(&prep, "ساڵانه", &opts);
        if hits.is_empty() {
            return Err("no match".into());
        }
        Ok(format!("{} matches", hits.len()))
    })());

    check("merge, split, rotate, delete", (|| {
        let merged = organize::merge(
            vec![
                organize::Source { bytes: report.clone(), password: String::new(), label: "a".into(), pages: Vec::new() },
                organize::Source { bytes: kurdish.clone(), password: String::new(), label: "b".into(), pages: Vec::new() },
            ],
            true,
        )?;
        let mut d = Document::open(merged, "").map_err(|e| e.to_string())?;
        let n = d.page_count();
        let parts = organize::split(&d, &organize::SplitMode::EveryN(2))?;
        organize::rotate(&d, &[0], 1)?;
        organize::delete(&mut d, &[n - 1])?;
        if d.page_count() != n - 1 || d.page(0)?.rotation() != 1 {
            return Err("pages not changed".into());
        }
        Ok(format!("{n} pages, {} parts", parts.len()))
    })());

    check("watermark and page numbers", (|| {
        let d = Document::open(report.clone(), "").map_err(|e| e.to_string())?;
        let n = d.page_count();
        stamp::watermark(&d, &all(n), &stamp::Watermark { text: "SELFTEST".into(), ..Default::default() })?;
        let marks = stamp::Marks { texts: [String::new(), String::new(), String::new(), String::new(), "Page {page} of {pages}".into(), String::new()], ..Default::default() };
        stamp::header_footer(&d, &all(n), &marks)?;
        let d2 = Document::open(d.save(false)?, "").map_err(|e| e.to_string())?;
        let t = text_of(&d2, 1)?;
        if !t.contains(&format!("Page 2 of {n}")) {
            return Err("added text not found".into());
        }
        Ok("page numbers found; watermark drawn".into())
    })());

    check("forms", (|| {
        let mut d = Document::open(form.clone(), "").map_err(|e| e.to_string())?;
        d.init_forms();
        let f = forms::fields(&mut d);
        let name = f.iter().find(|x| x.name == "full_name").ok_or("field missing")?;
        forms::set_text(&mut d, 0, name.annot, "Test Person")?;
        let flat = forms::flatten(&mut d, &[0])?;
        let d2 = Document::open(d.save(false)?, "").map_err(|e| e.to_string())?;
        if !text_of(&d2, 0)?.contains("Test Person") {
            return Err("value not on the page".into());
        }
        Ok(format!("{} fields, {flat} flattened", f.len()))
    })());

    check("password (AES-256)", (|| {
        let enc = security::protect(&report, "s3cret", "", security::Allow::default())?;
        match Document::open(enc.clone(), "") {
            Err(OpenError::Password) => {}
            _ => return Err("opened without the password".into()),
        }
        let d = Document::open(enc, "s3cret").map_err(|e| e.to_string())?;
        Ok(format!("revision {}", d.security_revision()))
    })());

    check("redaction", (|| {
        let invoice = crate::demo::invoice_pdf()?;
        let d = Document::open(invoice.clone(), "").map_err(|e| e.to_string())?;
        let page = d.page(0)?;
        let tp = page.text()?;
        let chars = tp.chars();
        let opts = search::Options::default();
        let prep = search::prepare(&chars, &opts);
        let mut marks = Vec::new();
        for (a, b) in search::find(&prep, "4111-2222-3333-4444", &opts) {
            for r in search::rects(&chars, a, b) {
                marks.push((0usize, r));
            }
        }
        drop(tp);
        drop(page);
        drop(d);
        if marks.is_empty() {
            return Err("number not found".into());
        }
        let (out, rep) = redact::redact(invoice, "", &marks, Some([0, 0, 0]))?;
        let d2 = Document::open(out, "").map_err(|e| e.to_string())?;
        if text_of(&d2, 0)?.contains("4111") {
            return Err("text still there".into());
        }
        Ok(format!("{} characters removed", rep.chars_removed))
    })());

    check("compress", (|| {
        let o = compress::compress(&report, &compress::Preset::Balanced.options())?;
        Document::open(o.bytes.clone(), "").map_err(|e| e.to_string())?;
        if o.after > o.before {
            return Err("grew".into());
        }
        Ok(format!("{} -> {}", pdf::human_size(o.before), pdf::human_size(o.after)))
    })());

    check("damaged files", (|| {
        let mut seed: u64 = 0x5eed_1234;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut tried = 0;
        for k in 0..60usize {
            let mut b = report.clone();
            match k % 3 {
                0 => b.truncate((next() as usize) % b.len()),
                1 => {
                    for _ in 0..20 {
                        let i = (next() as usize) % b.len();
                        b[i] = next() as u8;
                    }
                }
                _ => b = (0..(next() % 4000) as usize).map(|_| next() as u8).collect(),
            }
            let r = pdf::guarded("Opening", || {
                if let Ok(d) = Document::open(b, "") {
                    for p in 0..d.page_count().min(3) {
                        if let Ok(pg) = d.page(p) {
                            let _ = pg.text();
                        }
                    }
                }
                Ok(())
            });
            if r.is_err() {
                return Err(format!("case {k} panicked"));
            }
            tried += 1;
        }
        Ok(format!("{tried} damaged files handled"))
    })());

    ok
}

#[cfg(test)]
mod tests {
    use crate::pdf::{self, compress, lowlevel, security};
    use crate::pdfium::{self, Document};

    /// A PDF from object bodies (object i+1 = objs[i]); object 1 is the catalog.
    fn build(objs: &[String]) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            let o = match o.split_once("stream\n") {
                Some((dict, rest)) if o.ends_with("\nendstream") => {
                    let body = &rest[..rest.len() - "\nendstream".len()];
                    format!("{} /Length {} >>\nstream\n{body}\nendstream", dict.trim_end().trim_end_matches(">>"), body.len())
                }
                _ => o.clone(),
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

    /// Everything the viewer does with a file it opens.
    fn open_like_the_viewer(b: &[u8]) {
        let r = pdf::guarded("hostile", || {
            if let Ok(mut d) = Document::open(b.to_vec(), "") {
                if d.form_type() != 0 {
                    d.init_forms();
                }
                let _ = d.outline(5000);
                let _ = d.signatures();
                let _ = pdf::digsig::verify(&d, b);
                for p in 0..d.page_count().min(3) {
                    let _ = d.page_label(p);
                    if let Ok(pg) = d.page(p) {
                        let _ = pg.geom();
                        let _ = pg.text().map(|t| t.chars().len());
                        let _ = pg.links();
                        let _ = pdf::annot::list(&pg);
                        let _ = pg.fields();
                        let _ = pg.render(&pdfium::RenderRequest { scale: 0.05, region: None, opts: Default::default() });
                        let _ = pg.render(&pdfium::RenderRequest { scale: 1.0, region: Some([0, 0, 256, 256]), opts: Default::default() });
                    }
                }
                let _ = pdf::organize::extract(&d, &[0]);
            }
            let _ = lowlevel::privacy_report(b);
            Ok(())
        });
        assert!(r.is_ok(), "{r:?}");
    }

    const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 3 0 R";

    /// Scripts in a file never run: an open action, page actions and field
    /// actions that would write into a field leave it as it was.
    #[test]
    fn javascript_never_runs() {
        let _g = pdfium::lock();
        let js = "/S /JavaScript /JS (this.getField\\('victim'\\).value = 'PWNED'; app.launchURL\\('https://example.invalid/', true\\);)";
        let objs = vec![
            format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R] /DA (/Helv 12 Tf 0 g) /CO [5 0 R] >> /OpenAction << {js} >> /AA << /WC << {js} >> >> /Names << /JavaScript << /Names [(init) << {js} >>] >> >> >>"),
            "<< /Type /Pages /Kids [6 0 R] /Count 1 >>".into(),
            "<< >>\nstream\nBT /F1 12 Tf 72 700 Td (Form) Tj ET\nendstream".into(),
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (victim) /V (original) /Rect [72 600 300 620] /P 6 0 R /F 4 /DA (/Helv 12 Tf 0 g) >>".into(),
            format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T (trigger) /V () /Rect [72 500 300 520] /P 6 0 R /F 4 /DA (/Helv 12 Tf 0 g) /AA << /K << {js} >> /F << {js} >> /V << {js} >> /C << {js} >> /Fo << {js} >> /Bl << {js} >> >> >>"),
            format!("{PAGE} /Annots [4 0 R 5 0 R] /AA << /O << {js} >> /C << {js} >> >> >>"),
        ];
        let bytes = build(&objs);
        let mut d = Document::open(bytes.clone(), "").unwrap();
        d.init_forms();
        let fields = pdf::forms::fields(&mut d);
        let trigger = fields.iter().find(|f| f.name == "trigger").expect("trigger field");
        pdf::forms::set_text(&mut d, trigger.page, trigger.annot, "typed").unwrap();
        let fields = pdf::forms::fields(&mut d);
        let victim = fields.iter().find(|f| f.name == "victim").unwrap();
        assert_eq!(victim.value, "original", "a script ran");
        assert!(fields.iter().all(|f| f.value != "PWNED"));
        open_like_the_viewer(&bytes);
    }

    /// Launch actions are never turned into something openable, and only
    /// web and mail links are ever offered (after a click and a question).
    #[test]
    fn launch_and_odd_links_are_never_followed() {
        let _g = pdfium::lock();
        let link = |a: &str, y: i32| format!("<< /Type /Annot /Subtype /Link /Rect [72 {y} 300 {}] /A << {a} >> >>", y + 20);
        let objs = vec![
            "<< /Type /Catalog /Pages 2 0 R /OpenAction << /S /Launch /F (C:\\\\Windows\\\\System32\\\\calc.exe) >> >>".to_string(),
            "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".into(),
            "<< >>\nstream\nBT /F1 12 Tf 72 700 Td (Links) Tj ET\nendstream".into(),
            format!("{PAGE} /Annots [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R 10 0 R] >>"),
            link("/S /Launch /F (calc.exe) /Win << /F (cmd.exe) /P (/c calc) >>", 600),
            link("/S /URI /URI (javascript:app.alert\\(1\\))", 560),
            link("/S /URI /URI (file:///C:/Windows/System32/calc.exe)", 520),
            link("/S /URI /URI (https://example.com/page)", 480),
            link("/S /GoToE /T << /R /C /N (evil.pdf) >>", 440),
            link("/S /ImportData /F (data.fdf)", 400),
        ];
        let bytes = build(&objs);
        let d = Document::open(bytes.clone(), "").unwrap();
        let links = d.page(0).unwrap().links();
        let openable: Vec<String> = links
            .iter()
            .filter_map(|l| match &l.target {
                pdfium::LinkTarget::Uri(u) if crate::ui::viewer::openable_link(u) => Some(u.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(openable, vec!["https://example.com/page".to_string()], "{links:?}");
        for bad in ["javascript:alert(1)", "file:///c:/x.exe", "\\\\server\\share\\x.exe", "C:\\Windows\\calc.exe", "ms-settings:", "http://", "https://a.b/\u{0}x", "search-ms:query=x"] {
            assert!(!crate::ui::viewer::openable_link(bad), "{bad}");
        }
        for good in ["https://example.com", "HTTP://EXAMPLE.COM/a b", "mailto:someone@example.com"] {
            assert!(crate::ui::viewer::openable_link(good), "{good}");
        }
        open_like_the_viewer(&bytes);
    }

    /// Structures meant to make readers loop, recurse or allocate forever.
    #[test]
    fn hostile_structures_do_not_hang_or_crash() {
        let _g = pdfium::lock();
        let started = std::time::Instant::now();
        let content = "<< >>\nstream\nBT /F1 12 Tf 72 700 Td (Hostile) Tj ET\nendstream".to_string();
        let cases: Vec<Vec<String>> = vec![
            // Outline items that point at each other in a ring.
            vec![
                "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>".into(),
                "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".into(),
                content.clone(),
                format!("{PAGE} >>"),
                "<< /Type /Outlines /First 6 0 R /Last 7 0 R /Count 2 >>".into(),
                "<< /Title (A) /Parent 5 0 R /Next 7 0 R /First 7 0 R /Dest [4 0 R /Fit] >>".into(),
                "<< /Title (B) /Parent 5 0 R /Next 6 0 R /Prev 6 0 R /First 6 0 R /Dest [4 0 R /Fit] >>".into(),
            ],
            // A page tree that contains itself, and a huge Count.
            vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Kids [4 0 R 2 0 R 5 0 R] /Count 2147483647 >>".into(),
                content.clone(),
                format!("{PAGE} >>"),
                "<< /Type /Pages /Parent 2 0 R /Kids [2 0 R 5 0 R] /Count 99999999 >>".into(),
            ],
            // Absurd page sizes and matrices.
            vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Kids [4 0 R 5 0 R 6 0 R] /Count 3 >>".into(),
                "<< >>\nstream\n1e30 0 0 1e30 0 0 cm 0 0 1 1 re f BT /F1 1e20 Tf 0 0 Td (X) Tj ET\nendstream".into(),
                format!("{} /MediaBox [0 0 1e30 1e30] >>", PAGE.replace("/MediaBox [0 0 612 792] ", "")),
                format!("{} /MediaBox [0 0 14400 1] /Rotate 90 >>", PAGE.replace("/MediaBox [0 0 612 792] ", "")),
                format!("{} /MediaBox [5 5 5 5] /CropBox [-1e9 -1e9 1e9 1e9] /Rotate 45 >>", PAGE.replace("/MediaBox [0 0 612 792] ", "")),
            ],
            // Deep nesting in a dictionary and in the content.
            vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".into(),
                format!("<< >>\nstream\n{}0 0 m 1 1 l S{}\nendstream", "q ".repeat(20000), " Q".repeat(20000)),
                format!("{PAGE} /Deep {}1{} >>", "[".repeat(5000), "]".repeat(5000)),
            ],
            // An annotation whose appearance is a form that draws itself, and
            // a form XObject that draws itself.
            vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".into(),
                "<< >>\nstream\n/X1 Do\nendstream".into(),
                format!("{} /XObject << /X1 6 0 R >> >> /Contents 3 0 R /Annots [5 0 R] >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"),
                "<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /AP << /N 6 0 R >> /Popup 5 0 R /IRT 5 0 R >>".into(),
                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X1 6 0 R >> >> >>\nstream\n/X1 Do\nendstream".into(),
            ],
        ];
        for (i, objs) in cases.iter().enumerate() {
            let t = std::time::Instant::now();
            eprintln!("case {i}");
            open_like_the_viewer(&build(objs));
            assert!(t.elapsed().as_secs() < 20, "case {i} too slow: {:?}", t.elapsed());
        }
        assert!(started.elapsed().as_secs() < 60);
    }

    /// Random, truncated and bit-flipped files through every parser:
    /// PDFium, lopdf (hidden information, compress, password) and the
    /// signature checker. Nothing may panic or hang.
    #[test]
    fn fuzz_damaged_files() {
        let _g = pdfium::lock();
        let base = vec![
            crate::demo::report_pdf().unwrap(),
            crate::demo::form_pdf_bytes("F", &["A", "B"]),
            security::protect(&crate::demo::invoice_pdf().unwrap(), "pw", "", security::Allow::default()).unwrap(),
        ];
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let started = std::time::Instant::now();
        for k in 0..240usize {
            let src = &base[k % base.len()];
            let mut b = src.clone();
            match k % 4 {
                0 => b.truncate((next() as usize) % b.len()),
                1 => {
                    for _ in 0..(1 + next() % 40) {
                        let i = (next() as usize) % b.len();
                        b[i] = next() as u8;
                    }
                }
                2 => {
                    // Damage the cross-reference area and trailer.
                    let n = b.len();
                    for i in n.saturating_sub(400)..n {
                        if next() % 7 == 0 {
                            b[i] = b"0123456789 R obj<<>>/[]"[(next() % 23) as usize];
                        }
                    }
                }
                _ => b = (0..(next() % 6000) as usize).map(|_| next() as u8).collect(),
            }
            let r = pdf::guarded("fuzz", || {
                if let Ok(mut d) = Document::open(b.clone(), "") {
                    for p in 0..d.page_count().min(2) {
                        if let Ok(pg) = d.page(p) {
                            let _ = pg.text().map(|t| t.chars().len());
                            let _ = pg.render(&pdfium::RenderRequest { scale: 0.1, region: None, opts: Default::default() });
                        }
                    }
                    let _ = pdf::forms::fields(&mut d);
                    let _ = pdf::digsig::verify(&d, &b);
                }
                let _ = lowlevel::privacy_report(&b);
                let _ = lowlevel::scrub(&b, lowlevel::Scrub::default());
                let _ = compress::compress(&b, &compress::Preset::Strong.options());
                let _ = security::unprotect(b.clone(), "pw");
                Ok(())
            });
            assert!(r.is_ok(), "case {k}: {r:?}");
        }
        assert!(started.elapsed().as_secs() < 240, "too slow: {:?}", started.elapsed());
    }
}

