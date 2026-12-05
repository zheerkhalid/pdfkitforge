//! Work on the PDF objects themselves (lopdf): outlines, document
//! information, removing leftovers, and a compact writer with object streams.

use lopdf::{Dictionary, Document as LDoc, Object, ObjectId, Stream};
use std::collections::BTreeMap;
use std::io::Write;

/// Loads bytes with lopdf, catching panics on malformed files.
pub fn load(bytes: &[u8]) -> Result<LDoc, String> {
    super::guarded("Reading the PDF", || {
        let doc = LDoc::load_mem(bytes).map_err(|e| format!("The PDF structure could not be read ({e})."))?;
        if doc.is_encrypted() {
            return Err("The PDF is still encrypted.".into());
        }
        Ok(doc)
    })
}

/// Saves with lopdf (classic cross-reference table).
pub fn save(doc: &mut LDoc) -> Result<Vec<u8>, String> {
    super::guarded("Writing the PDF", || {
        let mut out = Vec::new();
        doc.save_to(&mut out).map_err(|e| format!("The PDF could not be written ({e})."))?;
        Ok(out)
    })
}

fn text_string(s: &str) -> Object {
    // PDFDocEncoding for ASCII, UTF-16BE with BOM otherwise.
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), lopdf::StringFormat::Literal)
    } else {
        let mut b = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(b, lopdf::StringFormat::Hexadecimal)
    }
}

/// Decodes a PDF text string (PDFDocEncoding, UTF-16BE or UTF-8 with BOM).
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).to_string()
    } else {
        bytes.iter().map(|&b| b as char).collect()
    }
}

fn page_ids(doc: &LDoc) -> Vec<ObjectId> {
    doc.get_pages().values().copied().collect()
}

/// Adds top-level outline entries (title, 0-based page), replacing any outline.
pub fn add_outline(bytes: &[u8], entries: &[(String, usize)]) -> Result<Vec<u8>, String> {
    let mut doc = load(bytes)?;
    let pages = page_ids(&doc);
    let root_id = doc.new_object_id();
    let ids: Vec<ObjectId> = entries.iter().map(|_| doc.new_object_id()).collect();
    for (i, (title, page)) in entries.iter().enumerate() {
        let Some(&pid) = pages.get(*page) else { continue };
        let mut d = Dictionary::new();
        d.set("Title", text_string(title));
        d.set("Parent", Object::Reference(root_id));
        d.set(
            "Dest",
            Object::Array(vec![Object::Reference(pid), Object::Name(b"Fit".to_vec())]),
        );
        if i > 0 {
            d.set("Prev", Object::Reference(ids[i - 1]));
        }
        if i + 1 < ids.len() {
            d.set("Next", Object::Reference(ids[i + 1]));
        }
        doc.objects.insert(ids[i], Object::Dictionary(d));
    }
    let mut root = Dictionary::new();
    root.set("Type", Object::Name(b"Outlines".to_vec()));
    if let (Some(f), Some(l)) = (ids.first(), ids.last()) {
        root.set("First", Object::Reference(*f));
        root.set("Last", Object::Reference(*l));
    }
    root.set("Count", Object::Integer(ids.len() as i64));
    doc.objects.insert(root_id, Object::Dictionary(root));
    let cat = doc.catalog_mut().map_err(|e| e.to_string())?;
    cat.set("Outlines", Object::Reference(root_id));
    cat.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
    save(&mut doc)
}

/// The document information fields shown and edited by the app.
pub const INFO_KEYS: [&str; 8] = [
    "Title",
    "Author",
    "Subject",
    "Keywords",
    "Creator",
    "Producer",
    "CreationDate",
    "ModDate",
];

/// Information dictionary values (empty when missing).
pub fn read_info(doc: &LDoc) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let info = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok().cloned());
    if let Some(info) = info {
        for (k, v) in info.iter() {
            let v = match doc.dereference(v) {
                Ok((_, Object::String(b, _))) => decode_text(b),
                Ok((_, Object::Name(n))) => String::from_utf8_lossy(n).to_string(),
                _ => continue,
            };
            out.insert(String::from_utf8_lossy(k).to_string(), v);
        }
    }
    out
}

/// What there is to remove for privacy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrivacyReport {
    pub info: BTreeMap<String, String>,
    pub has_xmp: bool,
    pub piece_info: bool,
    pub embedded_files: usize,
    pub javascript: bool,
    pub annotations_with_authors: usize,
    pub thumbnails: usize,
}

pub fn privacy_report(bytes: &[u8]) -> Result<PrivacyReport, String> {
    let doc = load(bytes)?;
    let mut r = PrivacyReport {
        info: read_info(&doc),
        ..Default::default()
    };
    if let Ok(cat) = doc.catalog() {
        r.has_xmp = cat.has(b"Metadata");
        r.piece_info = cat.has(b"PieceInfo");
        if let Ok(names) = cat.get(b"Names").and_then(|n| doc.dereference(n).map(|x| x.1.clone())) {
            if let Ok(d) = names.as_dict() {
                r.embedded_files = d.has(b"EmbeddedFiles") as usize;
                r.javascript = d.has(b"JavaScript");
            }
        }
        r.javascript |= cat.has(b"OpenAction") && format!("{:?}", cat.get(b"OpenAction")).contains("JavaScript");
    }
    for pid in page_ids(&doc) {
        if let Ok(p) = doc.get_dictionary(pid) {
            r.piece_info |= p.has(b"PieceInfo");
            r.has_xmp |= p.has(b"Metadata");
            if p.has(b"Thumb") {
                r.thumbnails += 1;
            }
        }
        if let Ok(annots) = doc.get_page_annotations(pid) {
            r.annotations_with_authors += annots.iter().filter(|a| a.has(b"T")).count();
        }
    }
    Ok(r)
}

/// What to remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrub {
    pub info_and_xmp: bool,
    pub annotation_authors: bool,
    pub javascript: bool,
    pub embedded_files: bool,
    pub thumbnails: bool,
}

impl Default for Scrub {
    fn default() -> Self {
        Scrub {
            info_and_xmp: true,
            annotation_authors: true,
            javascript: true,
            embedded_files: false,
            thumbnails: true,
        }
    }
}

/// Removes hidden information, then drops everything no longer referenced
/// (old revisions included, since the file is rewritten).
pub fn scrub(bytes: &[u8], what: Scrub) -> Result<Vec<u8>, String> {
    let mut doc = load(bytes)?;
    if what.info_and_xmp {
        doc.trailer.remove(b"Info");
        if let Ok(cat) = doc.catalog_mut() {
            cat.remove(b"Metadata");
            cat.remove(b"PieceInfo");
        }
    }
    if what.javascript {
        if let Ok(cat) = doc.catalog_mut() {
            if format!("{:?}", cat.get(b"OpenAction")).contains("JavaScript") {
                cat.remove(b"OpenAction");
            }
            cat.remove(b"AA");
        }
    }
    let names_id = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"Names").ok())
        .and_then(|o| o.as_reference().ok());
    let strip_names = |d: &mut Dictionary| {
        if what.javascript {
            d.remove(b"JavaScript");
        }
        if what.embedded_files {
            d.remove(b"EmbeddedFiles");
        }
    };
    match names_id {
        Some(id) => {
            if let Ok(d) = doc.get_dictionary_mut(id) {
                strip_names(d);
            }
        }
        None => {
            if let Ok(cat) = doc.catalog_mut() {
                if let Ok(Object::Dictionary(d)) = cat.get_mut(b"Names") {
                    strip_names(d);
                }
            }
        }
    }
    let pages = page_ids(&doc);
    for pid in &pages {
        if let Ok(p) = doc.get_dictionary_mut(*pid) {
            if what.info_and_xmp {
                p.remove(b"PieceInfo");
                p.remove(b"Metadata");
                p.remove(b"LastModified");
            }
            if what.thumbnails {
                p.remove(b"Thumb");
            }
            if what.javascript {
                p.remove(b"AA");
            }
        }
    }
    if what.annotation_authors || what.javascript {
        let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        for id in ids {
            if let Ok(Object::Dictionary(d)) = doc.get_object_mut(id) {
                let is_annot = d.has(b"Subtype") && d.has(b"Rect");
                if is_annot && what.annotation_authors {
                    d.remove(b"T");
                    d.remove(b"M");
                    d.remove(b"CreationDate");
                }
                if is_annot && what.javascript {
                    d.remove(b"AA");
                    if format!("{:?}", d.get(b"A")).contains("JavaScript") {
                        d.remove(b"A");
                    }
                }
            }
        }
    }
    doc.prune_objects();
    save(&mut doc)
}

/// Writes new information values (empty values remove the entry).
pub fn write_info(bytes: &[u8], values: &BTreeMap<String, String>) -> Result<Vec<u8>, String> {
    let mut doc = load(bytes)?;
    let mut info = Dictionary::new();
    let old = read_info(&doc);
    for (k, v) in old.iter().chain(values.iter()) {
        if v.trim().is_empty() {
            info.remove(k.as_bytes());
        } else {
            info.set(k.as_bytes().to_vec(), text_string(v));
        }
    }
    for (k, v) in values {
        if v.trim().is_empty() {
            info.remove(k.as_bytes());
        }
    }
    let id = doc.add_object(Object::Dictionary(info));
    doc.trailer.set("Info", Object::Reference(id));
    // XMP would contradict the new values; drop it.
    if let Ok(cat) = doc.catalog_mut() {
        cat.remove(b"Metadata");
    }
    doc.prune_objects();
    save(&mut doc)
}

/// Rewrites the file keeping only referenced objects: removes old revisions
/// and anything orphaned by an edit (used after redaction).
pub fn sanitize(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut doc = load(bytes)?;
    doc.prune_objects();
    doc.delete_zero_length_streams();
    write_compact(&mut doc)
}

/// Writes a compact file: streams compressed, small objects packed into
/// object streams, and a cross-reference stream (PDF 1.5).
pub fn write_compact(doc: &mut LDoc) -> Result<Vec<u8>, String> {
    super::guarded("Writing the PDF", || write_compact_inner(doc))
}

fn write_compact_inner(doc: &mut LDoc) -> Result<Vec<u8>, String> {
    doc.compress();
    // Renumber so the ids are dense.
    doc.renumber_objects();
    let max_id = doc.objects.keys().map(|id| id.0).max().unwrap_or(0);
    let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    // Entry per object number: (type, field2, field3).
    let mut entries: Vec<(u8, u64, u64)> = vec![(0, 0, 0xFFFF); max_id as usize + 1];
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    let mut packable: Vec<ObjectId> = Vec::new();
    for id in &ids {
        let obj = &doc.objects[id];
        let generation_zero = id.1 == 0;
        let is_stream = matches!(obj, Object::Stream(_));
        if !is_stream && generation_zero {
            packable.push(*id);
        } else {
            entries[id.0 as usize] = (1, out.len() as u64, id.1 as u64);
            write!(out, "{} {} obj\n", id.0, id.1).map_err(|e| e.to_string())?;
            write_obj(&mut out, obj).map_err(|e| e.to_string())?;
            out.extend_from_slice(b"\nendobj\n");
        }
    }
    let mut next_id = max_id + 1;
    for chunk in packable.chunks(200) {
        let stm_id = next_id;
        next_id += 1;
        let mut header = String::new();
        let mut body = Vec::new();
        for (i, id) in chunk.iter().enumerate() {
            header.push_str(&format!("{} {} ", id.0, body.len()));
            write_obj(&mut body, &doc.objects[id]).map_err(|e| e.to_string())?;
            body.push(b'\n');
            entries[id.0 as usize] = (2, stm_id as u64, i as u64);
        }
        let first = header.len();
        let mut content = header.into_bytes();
        content.extend_from_slice(&body);
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"ObjStm".to_vec()));
        dict.set("N", Object::Integer(chunk.len() as i64));
        dict.set("First", Object::Integer(first as i64));
        let mut stream = Stream::new(dict, content);
        let _ = stream.compress();
        entries.push((1, out.len() as u64, 0));
        write!(out, "{stm_id} 0 obj\n").map_err(|e| e.to_string())?;
        write_obj(&mut out, &Object::Stream(stream)).map_err(|e| e.to_string())?;
        out.extend_from_slice(b"\nendobj\n");
    }
    // The cross-reference stream itself.
    let xref_id = next_id;
    let xref_offset = out.len() as u64;
    entries.push((1, xref_offset, 0));
    let mut data = Vec::with_capacity(entries.len() * 7);
    for (t, a, b) in &entries {
        data.push(*t);
        data.extend_from_slice(&(*a as u32).to_be_bytes());
        data.extend_from_slice(&(*b as u16).to_be_bytes());
    }
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XRef".to_vec()));
    dict.set("Size", Object::Integer(entries.len() as i64));
    dict.set(
        "W",
        Object::Array(vec![Object::Integer(1), Object::Integer(4), Object::Integer(2)]),
    );
    for key in [b"Root".as_slice(), b"Info", b"ID", b"Encrypt"] {
        if let Ok(v) = doc.trailer.get(key) {
            dict.set(key.to_vec(), v.clone());
        }
    }
    let mut stream = Stream::new(dict, data);
    let _ = stream.compress();
    write!(out, "{xref_id} 0 obj\n").map_err(|e| e.to_string())?;
    write_obj(&mut out, &Object::Stream(stream)).map_err(|e| e.to_string())?;
    out.extend_from_slice(b"\nendobj\n");
    write!(out, "startxref\n{xref_offset}\n%%EOF\n").map_err(|e| e.to_string())?;
    Ok(out)
}

/// Every decoded stream and string of a file joined, for leak checks in
/// tests and the redaction report.
pub fn raw_dump(bytes: &[u8]) -> Vec<u8> {
    let Ok(doc) = LDoc::load_mem(bytes) else { return bytes.to_vec() };
    let mut out = Vec::new();
    for obj in doc.objects.values() {
        match obj {
            Object::Stream(s) => {
                out.extend(s.decompressed_content().unwrap_or_else(|_| s.content.clone()));
            }
            other => {
                let _ = write_obj(&mut out, other);
            }
        }
        out.push(b'\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, text_pdf};
    use crate::pdfium::{lock, Document};

    #[test]
    fn compact_writer_round_trips() {
        let _g = lock();
        let bytes = text_pdf(&[&["Alpha"], &["Beta"]]);
        let mut doc = load(&bytes).unwrap();
        let compact = write_compact(&mut doc).unwrap();
        // Readable by PDFium and lopdf.
        let t = all_text(&compact);
        assert!(t.contains("Alpha") && t.contains("Beta"));
        assert!(load(&compact).is_ok());
        assert!(String::from_utf8_lossy(&compact).contains("/ObjStm"));
        let pd = Document::open(compact, "").unwrap();
        assert_eq!(pd.page_count(), 2);
    }

    #[test]
    fn info_write_and_scrub() {
        let _g = lock();
        let bytes = text_pdf(&[&["Body"]]);
        let mut vals = BTreeMap::new();
        vals.insert("Author".to_string(), "ژیر خالید".to_string());
        vals.insert("Title".to_string(), "Quarterly report".to_string());
        let with = write_info(&bytes, &vals).unwrap();
        let doc = Document::open(with.clone(), "").unwrap();
        assert_eq!(doc.meta("Author"), "ژیر خالید");
        assert_eq!(doc.meta("Title"), "Quarterly report");
        let rep = privacy_report(&with).unwrap();
        assert_eq!(rep.info.get("Author").map(|s| s.as_str()), Some("ژیر خالید"));
        let clean = scrub(&with, Scrub::default()).unwrap();
        let doc = Document::open(clean.clone(), "").unwrap();
        assert_eq!(doc.meta("Author"), "");
        assert!(privacy_report(&clean).unwrap().info.is_empty());
        assert!(all_text(&clean).contains("Body"));
    }

    #[test]
    fn garbage_does_not_panic() {
        assert!(load(b"%PDF-1.4\n1 0 obj << /Type /Catalog").is_err());
        assert!(load(b"").is_err());
    }
}

/// Serialises one object (lopdf keeps its writer private).
pub fn write_obj(out: &mut Vec<u8>, obj: &Object) -> std::io::Result<()> {
    match obj {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Integer(i) => write!(out, "{i}")?,
        Object::Real(r) => {
            let s = format!("{:.5}", r);
            let s = s.trim_end_matches('0').trim_end_matches('.');
            out.extend_from_slice(if s.is_empty() || s == "-" { b"0" } else { s.as_bytes() });
        }
        Object::Name(n) => {
            out.push(b'/');
            for &b in n {
                if b.is_ascii_alphanumeric() || b"-_.+*".contains(&b) {
                    out.push(b);
                } else {
                    write!(out, "#{b:02X}")?;
                }
            }
        }
        Object::String(s, fmt) => match fmt {
            lopdf::StringFormat::Hexadecimal => {
                out.push(b'<');
                for b in s {
                    write!(out, "{b:02X}")?;
                }
                out.push(b'>');
            }
            lopdf::StringFormat::Literal => {
                out.push(b'(');
                for &b in s {
                    match b {
                        b'(' | b')' | b'\\' => {
                            out.push(b'\\');
                            out.push(b);
                        }
                        b'\r' => out.extend_from_slice(b"\\r"),
                        _ => out.push(b),
                    }
                }
                out.push(b')');
            }
        },
        Object::Array(a) => {
            out.push(b'[');
            for (i, o) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_obj(out, o)?;
            }
            out.push(b']');
        }
        Object::Dictionary(d) => write_dict(out, d)?,
        Object::Stream(s) => {
            let mut d = s.dict.clone();
            d.set("Length", Object::Integer(s.content.len() as i64));
            write_dict(out, &d)?;
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(&s.content);
            out.extend_from_slice(b"\nendstream");
        }
        Object::Reference(id) => write!(out, "{} {} R", id.0, id.1)?,
    }
    Ok(())
}

fn write_dict(out: &mut Vec<u8>, d: &Dictionary) -> std::io::Result<()> {
    out.extend_from_slice(b"<<");
    for (k, v) in d.iter() {
        write_obj(out, &Object::Name(k.clone()))?;
        out.push(b' ');
        write_obj(out, v)?;
        out.push(b' ');
    }
    out.extend_from_slice(b">>");
    Ok(())
}
