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
