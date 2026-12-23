//! Work on the PDF objects themselves (lopdf): outlines, document
//! information, removing leftovers, and a compact writer with object streams.

use lopdf::{Dictionary, Document as LDoc, Object, ObjectId, Stream};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;

/// Loads bytes with lopdf, catching panics on malformed files.
pub fn load(bytes: &[u8]) -> Result<LDoc, String> {
    super::guarded("Reading the PDF", || {
        // lopdf's parser recurses once per nesting level; a hostile file
        // nested thousands deep would overflow the stack (which no
        // catch_unwind can stop), so such files are refused first.
        if nesting_depth(bytes) > MAX_NESTING {
            return Err("The PDF structure is nested too deeply to be read safely.".into());
        }
        let doc = LDoc::load_mem(bytes).map_err(|e| format!("The PDF structure could not be read ({e})."))?;
        if doc.is_encrypted() {
            return Err("The PDF is still encrypted.".into());
        }
        Ok(doc)
    })
}

/// Deepest nesting of arrays and dictionaries accepted (real files stay
/// far below this).
const MAX_NESTING: usize = 256;

/// The deepest nesting of arrays and dictionaries in the file's objects
/// (strings, comments and stream data skipped).
pub fn nesting_depth(b: &[u8]) -> usize {
    let (mut i, mut depth, mut max) = (0usize, 0usize, 0usize);
    let n = b.len();
    while i < n {
        match b[i] {
            b'%' => {
                while i < n && b[i] != b'\n' && b[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                let mut level = 0usize;
                while i < n {
                    match b[i] {
                        b'\\' => i += 1,
                        b'(' => level += 1,
                        b')' => {
                            level -= 1;
                            if level == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if b.get(i + 1) == Some(&b'<') => {
                depth += 1;
                max = max.max(depth);
                i += 1;
            }
            b'<' => {
                while i < n && b[i] != b'>' {
                    i += 1;
                }
            }
            b'>' if b.get(i + 1) == Some(&b'>') => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'[' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' => depth = depth.saturating_sub(1),
            b's' if b[i..].starts_with(b"stream") && (b.get(i + 6) == Some(&b'\n') || b.get(i + 6) == Some(&b'\r')) && (i == 0 || !b[i - 1].is_ascii_alphabetic()) => {
                // Skip the data up to "endstream".
                let rest = &b[i + 6..];
                match rest.windows(9).position(|w| w == b"endstream") {
                    Some(p) => i += 6 + p + 8,
                    None => break,
                }
                depth = 0;
            }
            _ => {}
        }
        i += 1;
    }
    max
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
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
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
    let nodes: Vec<OutlineNode> = entries
        .iter()
        .map(|(t, p)| OutlineNode { title: t.clone(), page: *p, y: None, children: Vec::new() })
        .collect();
    write_outline(bytes, &nodes)
}

/// A bookmark to write: a 0-based page, optionally a height on it.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub title: String,
    pub page: usize,
    pub y: Option<f32>,
    pub children: Vec<OutlineNode>,
}

fn dest_array(pid: ObjectId, y: Option<f32>) -> Object {
    match y {
        Some(y) => Object::Array(vec![
            Object::Reference(pid),
            Object::Name(b"XYZ".to_vec()),
            Object::Null,
            Object::from(y),
            Object::Null,
        ]),
        None => Object::Array(vec![Object::Reference(pid), Object::Name(b"Fit".to_vec())]),
    }
}

/// Writes the items of one outline level under `parent`; returns the ids of
/// the items written and the number of visible descendants.
fn write_outline_level(doc: &mut LDoc, pages: &[ObjectId], parent: ObjectId, nodes: &[OutlineNode], depth: usize) -> (Vec<ObjectId>, i64) {
    let nodes: Vec<&OutlineNode> = nodes.iter().filter(|n| n.page < pages.len()).collect();
    let ids: Vec<ObjectId> = nodes.iter().map(|_| doc.new_object_id()).collect();
    let mut count = 0;
    for (i, n) in nodes.iter().enumerate() {
        let mut d = Dictionary::new();
        d.set("Title", text_string(&n.title));
        d.set("Parent", Object::Reference(parent));
        d.set("Dest", dest_array(pages[n.page], n.y));
        if i > 0 {
            d.set("Prev", Object::Reference(ids[i - 1]));
        }
        if i + 1 < ids.len() {
            d.set("Next", Object::Reference(ids[i + 1]));
        }
        if depth < 32 && !n.children.is_empty() {
            let (kids, _) = write_outline_level(doc, pages, ids[i], &n.children, depth + 1);
            if let (Some(f), Some(l)) = (kids.first(), kids.last()) {
                d.set("First", Object::Reference(*f));
                d.set("Last", Object::Reference(*l));
                // Closed: negative count of direct children.
                d.set("Count", Object::Integer(-(kids.len() as i64)));
            }
        }
        doc.objects.insert(ids[i], Object::Dictionary(d));
        count += 1;
    }
    (ids, count)
}

/// Replaces the outline (bookmarks) with `nodes`; entries pointing past the
/// last page are left out. No entries removes the outline.
pub fn write_outline(bytes: &[u8], nodes: &[OutlineNode]) -> Result<Vec<u8>, String> {
    let mut doc = load(bytes)?;
    let pages = page_ids(&doc);
    let root_id = doc.new_object_id();
    let (ids, count) = write_outline_level(&mut doc, &pages, root_id, nodes, 0);
    let cat = doc.catalog_mut().map_err(|e| e.to_string())?;
    if ids.is_empty() {
        cat.remove(b"Outlines");
        doc.prune_objects();
        return save(&mut doc);
    }
    cat.set("Outlines", Object::Reference(root_id));
    cat.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
    let mut root = Dictionary::new();
    root.set("Type", Object::Name(b"Outlines".to_vec()));
    if let (Some(f), Some(l)) = (ids.first(), ids.last()) {
        root.set("First", Object::Reference(*f));
        root.set("Last", Object::Reference(*l));
    }
    root.set("Count", Object::Integer(count));
    doc.objects.insert(root_id, Object::Dictionary(root));
    doc.prune_objects();
    save(&mut doc)
}

/// What to do with a link to a page, found by its rectangle on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkFix {
    pub page: usize,
    pub rect: [f32; 4],
    /// New target page and height; None removes the link.
    pub target: Option<(usize, Option<f32>)>,
}

/// Points links (by page and rectangle) at the given pages, or removes them.
pub fn fix_links(bytes: &[u8], fixes: &[LinkFix]) -> Result<Vec<u8>, String> {
    if fixes.is_empty() {
        return Ok(bytes.to_vec());
    }
    let mut doc = load(bytes)?;
    let pages = page_ids(&doc);
    let num = |o: &Object| o.as_float().ok().or_else(|| o.as_i64().ok().map(|v| v as f32)).unwrap_or(f32::NAN);
    for (pi, pid) in pages.iter().enumerate() {
        let mine: Vec<&LinkFix> = fixes.iter().filter(|f| f.page == pi).collect();
        if mine.is_empty() {
            continue;
        }
        let annots: Vec<Object> = match doc.get_dictionary(*pid).ok().and_then(|p| p.get(b"Annots").ok()).cloned() {
            Some(Object::Reference(r)) => doc.get_object(r).ok().and_then(|o| o.as_array().ok()).cloned().unwrap_or_default(),
            Some(Object::Array(a)) => a,
            _ => continue,
        };
        let mut keep = Vec::new();
        let mut used = vec![false; mine.len()];
        for a in annots {
            let aid = a.as_reference().ok();
            let dict = match &a {
                Object::Reference(r) => doc.get_dictionary(*r).ok().cloned(),
                Object::Dictionary(d) => Some(d.clone()),
                _ => None,
            };
            let is_link = dict.as_ref().and_then(|d| d.get(b"Subtype").ok()).and_then(|s| s.as_name().ok()) == Some(b"Link".as_slice());
            let rect: Option<[f32; 4]> = dict.as_ref().and_then(|d| d.get(b"Rect").ok()).and_then(|r| r.as_array().ok()).and_then(|r| {
                (r.len() == 4).then(|| {
                    let v: Vec<f32> = r.iter().map(num).collect();
                    [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])]
                })
            });
            let hit = match (is_link, rect) {
                (true, Some(r)) => mine.iter().enumerate().position(|(k, f)| {
                    !used[k] && f.rect.iter().zip(r.iter()).all(|(x, y)| (x - y).abs() < 0.5)
                }),
                _ => None,
            };
            let Some(k) = hit else {
                keep.push(a);
                continue;
            };
            used[k] = true;
            let Some((target, y)) = mine[k].target else { continue };
            let Some(&tid) = pages.get(target) else { continue };
            let Some(mut d) = dict else { continue };
            d.remove(b"A");
            d.set("Dest", dest_array(tid, y));
            match aid {
                Some(id) => {
                    doc.objects.insert(id, Object::Dictionary(d));
                    keep.push(a);
                }
                None => keep.push(Object::Dictionary(d)),
            }
        }
        if let Ok(p) = doc.get_dictionary_mut(*pid) {
            p.set("Annots", Object::Array(keep));
        }
    }
    doc.prune_objects();
    save(&mut doc)
}

/// What a form's pages need besides themselves: the default look and the
/// fonts and other resources its fields refer to by name.
#[derive(Default)]
pub struct FormBasics {
    da: Option<Object>,
    q: Option<Object>,
    dr: Dictionary,
    /// The fields above the boxes (without their /Kids and /Parent), and what
    /// each belongs to. Copying pages leaves these behind.
    fields: BTreeMap<ObjectId, (Dictionary, Option<ObjectId>)>,
    /// For every page the field of each of its boxes, in order.
    pages: Vec<Vec<Option<ObjectId>>>,
    /// Everything the look and the fields refer to.
    objects: BTreeMap<ObjectId, Object>,
}

/// The form boxes of a page, in order.
fn widgets(doc: &LDoc, page: ObjectId) -> Vec<ObjectId> {
    page_annots(doc, page).iter().filter_map(|o| o.as_reference().ok()).filter(|id| doc.get_dictionary(*id).is_ok_and(is_widget)).collect()
}

fn collect_refs(doc: &LDoc, obj: &Object, out: &mut BTreeMap<ObjectId, Object>) {
    match obj {
        Object::Reference(id) => {
            if !out.contains_key(id) {
                if let Ok(o) = doc.get_object(*id) {
                    out.insert(*id, o.clone());
                    collect_refs(doc, o, out);
                }
            }
        }
        Object::Array(v) => v.iter().for_each(|o| collect_refs(doc, o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| collect_refs(doc, o, out)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, o)| collect_refs(doc, o, out)),
        _ => {}
    }
}

/// Reads the basics of the form in a file (`None`: it has no form).
pub fn form_basics(bytes: &[u8]) -> Result<Option<FormBasics>, String> {
    let doc = load(bytes)?;
    let form = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok()).and_then(|o| doc.dereference(o).ok()).and_then(|(_, o)| o.as_dict().ok());
    let Some(form) = form else { return Ok(None) };
    let value = |k: &[u8]| form.get(k).ok().and_then(|o| doc.dereference(o).ok()).map(|(_, o)| o.clone());
    let mut b = FormBasics { da: value(b"DA"), q: value(b"Q"), ..Default::default() };
    if let Some(Object::Dictionary(dr)) = value(b"DR") {
        for (kind, names) in dr.iter() {
            // The lists of names are taken out of their references, so that
            // the lists of several forms can be joined.
            let Ok((_, names)) = doc.dereference(names) else { continue };
            collect_refs(&doc, names, &mut b.objects);
            b.dr.set(kind.clone(), names.clone());
        }
    }
    for page in page_ids(&doc) {
        let mut list = Vec::new();
        for id in widgets(&doc, page) {
            let up = |id: ObjectId| doc.get_dictionary(id).ok().and_then(|d| d.get(b"Parent").ok()).and_then(|o| o.as_reference().ok()).filter(|p| doc.get_dictionary(*p).is_ok());
            let first = up(id);
            list.push(first);
            let mut next = first;
            // Ends at a field seen before, so also in a damaged file's loop.
            while let Some(f) = next.filter(|f| !b.fields.contains_key(f)) {
                let mut d = doc.get_dictionary(f).cloned().unwrap_or_default();
                d.remove(b"Kids");
                d.remove(b"Parent");
                collect_refs(&doc, &Object::Dictionary(d.clone()), &mut b.objects);
                next = up(f);
                b.fields.insert(f, (d, next));
            }
        }
        b.pages.push(list);
    }
    Ok(Some(b))
}

fn renumber(obj: &mut Object, ids: &BTreeMap<ObjectId, ObjectId>) {
    match obj {
        Object::Reference(id) => match ids.get(id) {
            Some(new) => *id = *new,
            None => *obj = Object::Null,
        },
        Object::Array(v) => v.iter_mut().for_each(|o| renumber(o, ids)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| renumber(o, ids)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| renumber(o, ids)),
        _ => {}
    }
}

/// Makes fields on copied pages into a form again: copying pages takes the
/// boxes along but not the form that lists them, so they looked right and
/// could not be filled in. `parts`: for each source file its form and which
/// of its pages were taken, in order. Fields of different files with the
/// same name are different fields, so later ones get a number.
pub fn restore_forms(bytes: Vec<u8>, parts: &[(Option<&FormBasics>, &[usize])]) -> Result<Vec<u8>, String> {
    if parts.iter().all(|p| p.0.is_none()) {
        return Ok(bytes);
    }
    let mut doc = load(&bytes)?;
    let pages = page_ids(&doc);
    let mut names: HashSet<Vec<u8>> = HashSet::new();
    let mut fields: Vec<Object> = Vec::new();
    let mut form = Dictionary::new();
    let mut dr = Dictionary::new();
    let mut start = 0;
    for (basics, taken) in parts {
        let mine = pages[start.min(pages.len())..(start + taken.len()).min(pages.len())].to_vec();
        start += taken.len();
        let Some(b) = basics else { continue };
        let ids: BTreeMap<ObjectId, ObjectId> = b.objects.keys().map(|id| (*id, doc.new_object_id())).collect();
        let mut tops: Vec<ObjectId> = Vec::new();
        let mut made: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        for (page, from) in mine.iter().zip(*taken) {
            let boxes = widgets(&doc, *page);
            let above = b.pages.get(*from).filter(|v| v.len() == boxes.len());
            for (k, id) in boxes.iter().enumerate() {
                let parent = above.and_then(|v| v[k]);
                // The kind may be written on any level.
                let mut kind = doc.get_dictionary(*id).ok().and_then(|d| d.get(b"FT").ok()).cloned();
                let mut next = parent;
                for _ in 0..32 {
                    let Some((d, up)) = next.filter(|_| kind.is_none()).and_then(|f| b.fields.get(&f)) else { break };
                    kind = d.get(b"FT").ok().cloned();
                    next = *up;
                }
                // A signature does not hold for a copy of some pages: only
                // its picture stays.
                if !kind.is_some_and(|k| k.as_name().is_ok_and(|n| n != b"Sig")) {
                    continue;
                }
                // Build the fields above this box, as far as not done yet.
                let (mut child, mut next) = (*id, parent);
                loop {
                    let Some(old) = next else {
                        if !tops.contains(&child) {
                            tops.push(child);
                        }
                        break;
                    };
                    let Some((d, up)) = b.fields.get(&old) else { break };
                    let known = made.get(&old).copied();
                    let new = known.unwrap_or_else(|| {
                        let mut o = Object::Dictionary(d.clone());
                        renumber(&mut o, &ids);
                        doc.add_object(o)
                    });
                    made.insert(old, new);
                    if let Ok(c) = doc.get_dictionary_mut(child) {
                        c.set("Parent", Object::Reference(new));
                    }
                    if let Ok(p) = doc.get_dictionary_mut(new) {
                        let mut kids = p.get(b"Kids").and_then(|o| o.as_array()).cloned().unwrap_or_default();
                        kids.push(Object::Reference(child));
                        p.set("Kids", Object::Array(kids));
                    }
                    if known.is_some() {
                        break;
                    }
                    (child, next) = (new, *up);
                }
            }
        }
        for top in tops {
            let Ok(d) = doc.get_dictionary_mut(top) else { continue };
            if let Ok(Object::String(t, _)) = d.get(b"T") {
                let name = decode_text(t);
                let mut unique = t.clone();
                let mut k = 2;
                while names.contains(&unique) {
                    let new = text_string(&format!("{name}_{k}"));
                    unique = new.as_str().map(|s| s.to_vec()).unwrap_or_default();
                    d.set("T", new);
                    k += 1;
                }
                names.insert(unique);
            }
            fields.push(Object::Reference(top));
        }
        // Fonts and looks. A name two forms use for different things keeps
        // the first meaning.
        for (id, o) in &b.objects {
            let mut o = o.clone();
            renumber(&mut o, &ids);
            doc.objects.insert(ids[id], o);
        }
        for (kind, list) in b.dr.iter() {
            let mut list = list.clone();
            renumber(&mut list, &ids);
            match (dr.get_mut(kind), list) {
                (Ok(Object::Dictionary(have)), Object::Dictionary(more)) => {
                    for (k, v) in more.iter() {
                        if !have.has(k) {
                            have.set(k.clone(), v.clone());
                        }
                    }
                }
                (Ok(_), _) => {}
                (Err(_), list) => dr.set(kind.clone(), list),
            }
        }
        for (key, v) in [("DA", &b.da), ("Q", &b.q)] {
            if let (false, Some(v)) = (form.has(key.as_bytes()), v) {
                form.set(key, v.clone());
            }
        }
    }
    if fields.is_empty() {
        return Ok(bytes);
    }
    form.set("Fields", Object::Array(fields));
    form.set("DR", Object::Dictionary(dr));
    let id = doc.add_object(Object::Dictionary(form));
    doc.catalog_mut().map_err(|e| e.to_string())?.set("AcroForm", Object::Reference(id));
    doc.prune_objects();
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
                r.embedded_files = d.get(b"EmbeddedFiles").map(|t| count_names(&doc, t, 0)).unwrap_or(0);
            }
        }
    }
    r.javascript = doc.objects.values().any(|o| has_script(o, 0));
    for pid in page_ids(&doc) {
        if let Ok(p) = doc.get_dictionary(pid) {
            r.piece_info |= p.has(b"PieceInfo");
            r.has_xmp |= p.has(b"Metadata");
            if p.has(b"Thumb") {
                r.thumbnails += 1;
            }
        }
        if let Ok(annots) = doc.get_page_annotations(pid) {
            // The /T of a form field is its name, not an author.
            r.annotations_with_authors += annots.iter().filter(|a| a.has(b"T") && !is_widget(a)).count();
            r.embedded_files += annots.iter().filter(|a| is_file_note(a)).count();
        }
    }
    Ok(r)
}

fn is_widget(d: &Dictionary) -> bool {
    d.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"Widget").unwrap_or(false)
}

/// A file attached to a spot on a page.
fn is_file_note(d: &Dictionary) -> bool {
    d.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"FileAttachment").unwrap_or(false)
}

/// How many entries a name tree holds.
fn count_names(doc: &LDoc, tree: &Object, depth: usize) -> usize {
    let Ok((_, Object::Dictionary(d))) = doc.dereference(tree) else { return 0 };
    let list = |k: &[u8]| match d.get(k).map(|o| doc.dereference(o)) {
        Ok(Ok((_, Object::Array(v)))) => v.clone(),
        _ => Vec::new(),
    };
    let own = list(b"Names").len() / 2;
    if depth > 16 {
        return own;
    }
    own + list(b"Kids").iter().map(|k| count_names(doc, k, depth + 1)).sum::<usize>()
}

/// Whether a dictionary is an action that runs JavaScript.
fn is_script(d: &Dictionary) -> bool {
    d.get(b"S").and_then(|o| o.as_name()).map(|n| n == b"JavaScript").unwrap_or(false) || d.has(b"JS")
}

fn has_script(obj: &Object, depth: usize) -> bool {
    match obj {
        _ if depth > 32 => false,
        Object::Dictionary(d) => is_script(d) || d.iter().any(|(_, o)| has_script(o, depth + 1)),
        Object::Array(v) => v.iter().any(|o| has_script(o, depth + 1)),
        Object::Stream(s) => s.dict.iter().any(|(_, o)| has_script(o, depth + 1)),
        _ => false,
    }
}

/// Empties every JavaScript action, wherever it hangs: actions are often
/// separate objects that only a number points at.
fn drop_scripts(obj: &mut Object, depth: usize) {
    match obj {
        _ if depth > 32 => {}
        Object::Dictionary(d) => {
            if is_script(d) {
                *d = Dictionary::new();
                return;
            }
            d.remove(b"AA");
            d.iter_mut().for_each(|(_, o)| drop_scripts(o, depth + 1));
        }
        Object::Array(v) => v.iter_mut().for_each(|o| drop_scripts(o, depth + 1)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| drop_scripts(o, depth + 1)),
        _ => {}
    }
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
        doc.objects.values_mut().for_each(|o| drop_scripts(o, 0));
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
            if what.embedded_files {
                p.remove(b"AF");
            }
        }
        if what.embedded_files {
            let annots = page_annots(&doc, *pid);
            let keep: Vec<Object> = annots.iter().filter(|a| !matches!(doc.dereference(a), Ok((_, Object::Dictionary(d))) if is_file_note(d))).cloned().collect();
            if keep.len() != annots.len() {
                set_page_annots(&mut doc, *pid, keep);
            }
        }
    }
    if what.embedded_files {
        if let Ok(cat) = doc.catalog_mut() {
            cat.remove(b"AF");
        }
    }
    if what.annotation_authors {
        let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        for id in ids {
            if let Ok(Object::Dictionary(d)) = doc.get_object_mut(id) {
                // The /T of a form field is its name: without it the form
                // can no longer be filled in.
                if d.has(b"Subtype") && d.has(b"Rect") && !is_widget(d) {
                    d.remove(b"T");
                    d.remove(b"M");
                    d.remove(b"CreationDate");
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

/// The decoded data of a stream (as stored when it has no filter).
fn stream_bytes(s: &Stream) -> Vec<u8> {
    if s.dict.has(b"Filter") {
        s.decompressed_content().unwrap_or_else(|_| s.content.clone())
    } else {
        s.content.clone()
    }
}

/// What replaces searched text that is redacted outside the pages.
pub const REDACTED: &str = "[redacted]";

fn is_annot(d: &Dictionary) -> bool {
    d.has(b"Rect") && d.get(b"Subtype").and_then(|o| o.as_name()).is_ok() && d.get(b"Type").and_then(|o| o.as_name()).map(|n| n == b"Annot").unwrap_or(true)
}

/// The entries of a page's /Annots (resolving an indirect array).
fn page_annots(doc: &LDoc, pid: ObjectId) -> Vec<Object> {
    let Ok(p) = doc.get_dictionary(pid) else { return Vec::new() };
    let Ok(a) = p.get(b"Annots") else { return Vec::new() };
    match doc.dereference(a) {
        Ok((_, Object::Array(v))) => v.clone(),
        _ => Vec::new(),
    }
}

fn set_page_annots(doc: &mut LDoc, pid: ObjectId, annots: Vec<Object>) {
    if let Ok(p) = doc.get_dictionary_mut(pid) {
        if annots.is_empty() {
            p.remove(b"Annots");
        } else {
            p.set("Annots", Object::Array(annots));
        }
    }
}

/// Whether a string anywhere in `obj` matches. Follows references only
/// under the keys that hold an annotation's own text (actions, the parent
/// field with its value); appearance streams and page links are skipped.
fn mentions(doc: &LDoc, obj: &Object, has: &dyn Fn(&str) -> bool, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    match obj {
        Object::String(b, _) => has(&decode_text(b)),
        Object::Array(v) => v.iter().any(|o| mentions(doc, o, has, depth + 1)),
        Object::Dictionary(d) => d.iter().any(|(k, v)| match k.as_slice() {
            b"P" | b"AP" | b"Popup" | b"IRT" | b"Kids" | b"Next" => false,
            b"A" | b"Parent" | b"AA" | b"RC" => match v {
                Object::Reference(id) => doc.get_object(*id).map(|o| mentions(doc, o, has, depth + 1)).unwrap_or(false),
                _ => mentions(doc, v, has, depth + 1),
            },
            _ => !matches!(v, Object::Reference(_)) && mentions(doc, v, has, depth + 1),
        }),
        Object::Stream(s) => mentions(doc, &Object::Dictionary(s.dict.clone()), has, depth + 1)
            || (depth > 0 && has(&String::from_utf8_lossy(&stream_bytes(s)))),
        _ => false,
    }
}

/// Replaces matches in every string inside `obj`; returns how many changed.
fn replace_strings(obj: &mut Object, rep: &dyn Fn(&str) -> Option<String>) -> usize {
    match obj {
        Object::String(b, _) => {
            let text = decode_text(b);
            match rep(&text) {
                Some(new) => {
                    *obj = text_string(&new);
                    1
                }
                None => 0,
            }
        }
        Object::Array(v) => v.iter_mut().map(|o| replace_strings(o, rep)).sum(),
        Object::Dictionary(d) => d.iter_mut().map(|(_, v)| replace_strings(v, rep)).sum(),
        Object::Stream(s) => s.dict.iter_mut().map(|(_, v)| replace_strings(v, rep)).sum(),
        _ => 0,
    }
}

/// Keeps the fields of a form whose widgets are still on a page; returns
/// whether `id` stays. `kept` collects the fields that stay.
fn prune_field(doc: &mut LDoc, id: ObjectId, live: &HashSet<ObjectId>, kept: &mut HashSet<ObjectId>, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let Ok(d) = doc.get_dictionary(id) else { return false };
    let is_widget = d.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"Widget").unwrap_or(false);
    let kids: Option<Vec<Object>> = d.get(b"Kids").ok().and_then(|k| match doc.dereference(k) {
        Ok((_, Object::Array(v))) => Some(v.clone()),
        _ => None,
    });
    let stays = match kids {
        Some(kids) => {
            let mut left = Vec::new();
            for k in kids {
                let keep = match k.as_reference() {
                    Ok(r) => prune_field(doc, r, live, kept, depth + 1),
                    Err(_) => false,
                };
                if keep {
                    left.push(k);
                }
            }
            let any = !left.is_empty();
            if let Ok(d) = doc.get_dictionary_mut(id) {
                d.set("Kids", Object::Array(left));
            }
            any || (is_widget && live.contains(&id))
        }
        None => !is_widget || live.contains(&id),
    };
    if stays {
        kept.insert(id);
    }
    stays
}

/// Descriptions of removed content found during redaction: replacement
/// texts (`ActualText`, `Alt`, `E`) of the marked content that was cut, and
/// marked-content ids per page index.
#[derive(Clone, Debug, Default)]
pub struct Hidden {
    pub strings: HashSet<String>,
    pub mcids: BTreeMap<usize, HashSet<i32>>,
}

const DESCRIPTION_KEYS: [&[u8]; 3] = [b"ActualText", b"Alt", b"E"];

fn strip_descriptions(obj: &mut Object, strings: &HashSet<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    match obj {
        Object::Dictionary(d) => {
            for k in DESCRIPTION_KEYS {
                if let Ok(Object::String(b, _)) = d.get(k) {
                    if strings.contains(&decode_text(b)) {
                        d.remove(k);
                    }
                }
            }
            for (_, v) in d.iter_mut() {
                strip_descriptions(v, strings, depth + 1);
            }
        }
        Object::Array(v) => v.iter_mut().for_each(|o| strip_descriptions(o, strings, depth + 1)),
        Object::Stream(s) => {
            let mut d = Object::Dictionary(std::mem::take(&mut s.dict));
            strip_descriptions(&mut d, strings, depth + 1);
            if let Object::Dictionary(d) = d {
                s.dict = d;
            }
        }
        _ => {}
    }
}

/// Collects the structure elements that own a marked-content id listed in
/// `hidden` (directly, not through child elements). Returns whether `obj`
/// itself is such a marked-content reference.
fn struct_owners(doc: &LDoc, obj: &Object, pg: Option<ObjectId>, pages: &BTreeMap<ObjectId, usize>, hidden: &Hidden, depth: usize, out: &mut Vec<ObjectId>) -> bool {
    if depth > 64 {
        return false;
    }
    let removed = |pg: Option<ObjectId>, mcid: i64| pg.and_then(|p| pages.get(&p)).and_then(|i| hidden.mcids.get(i)).map(|set| set.contains(&(mcid as i32))).unwrap_or(false);
    match obj {
        Object::Integer(n) => removed(pg, *n),
        Object::Array(v) => {
            let mut any = false;
            for o in v {
                any |= struct_owners(doc, o, pg, pages, hidden, depth + 1, out);
            }
            any
        }
        Object::Reference(id) => {
            let Ok(Object::Dictionary(d)) = doc.get_object(*id) else { return false };
            if d.has(b"MCID") || d.has(b"Obj") {
                return struct_owners(doc, &Object::Dictionary(d.clone()), pg, pages, hidden, depth + 1, out);
            }
            let pg = d.get(b"Pg").and_then(|o| o.as_reference()).ok().or(pg);
            let owns = d.get(b"K").map(|k| struct_owners(doc, k, pg, pages, hidden, depth + 1, out)).unwrap_or(false);
            if owns {
                out.push(*id);
            }
            false
        }
        Object::Dictionary(d) => {
            let pg = d.get(b"Pg").and_then(|o| o.as_reference()).ok().or(pg);
            match d.get(b"MCID") {
                Ok(Object::Integer(n)) => removed(pg, *n),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Removes descriptions of content that was redacted: replacement texts
/// equal to those of cut marked content, and those of structure elements
/// whose marked content was cut.
fn drop_replacement_texts(doc: &mut LDoc, hidden: &Hidden) {
    if !hidden.strings.is_empty() {
        let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        for id in ids {
            if let Some(o) = doc.objects.get_mut(&id) {
                strip_descriptions(o, &hidden.strings, 0);
            }
        }
    }
    if hidden.mcids.values().all(|s| s.is_empty()) {
        return;
    }
    let pages: BTreeMap<ObjectId, usize> = doc.get_pages().into_iter().map(|(n, id)| (id, n as usize - 1)).collect();
    let k = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"StructTreeRoot").ok())
        .and_then(|r| doc.dereference(r).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .and_then(|d| d.get(b"K").ok().cloned());
    let Some(k) = k else { return };
    let mut owners = Vec::new();
    struct_owners(doc, &k, None, &pages, hidden, 0, &mut owners);
    for id in owners {
        if let Ok(d) = doc.get_dictionary_mut(id) {
            for key in DESCRIPTION_KEYS {
                d.remove(key);
            }
        }
    }
}

/// After redaction: removes what still points at deleted annotations (form
/// fields and their values, pop-ups, replies) and blanks those annotations,
/// drops page thumbnails and private application data, and replaces
/// `terms` (text marked by searching) outside the page content:
/// annotations that mention it are deleted, strings (document information,
/// bookmarks, page labels…) have it replaced, XMP metadata that contains it
/// is emptied. The file is then rewritten keeping only what is in use, as a
/// single revision. Returns the file and how many strings or metadata
/// streams were changed for `terms`.
pub fn clean_after_redaction(bytes: &[u8], terms: &[(String, crate::pdf::search::Options)], hidden: &Hidden) -> Result<(Vec<u8>, usize), String> {
    use crate::pdf::search::replace_matches;
    let mut doc = load(bytes)?;
    let mut changed = 0;
    let pages = page_ids(&doc);
    // Thumbnails and private application data may still show what was removed.
    for pid in &pages {
        if let Ok(p) = doc.get_dictionary_mut(*pid) {
            p.remove(b"Thumb");
            p.remove(b"PieceInfo");
        }
    }
    if let Ok(cat) = doc.catalog_mut() {
        cat.remove(b"PieceInfo");
    }
    let terms: Vec<&(String, crate::pdf::search::Options)> = terms.iter().filter(|t| !t.0.trim().is_empty()).collect();
    let has = |s: &str| terms.iter().any(|(t, o)| replace_matches(s, t, o, "").is_some());
    let rep = |s: &str| {
        let mut cur: Option<String> = None;
        for (t, o) in &terms {
            if let Some(n) = replace_matches(cur.as_deref().unwrap_or(s), t, o, REDACTED) {
                cur = Some(n);
            }
        }
        cur
    };

    // Annotations that mention a searched term go, like those touching a mark.
    if !terms.is_empty() {
        for pid in &pages {
            let annots = page_annots(&doc, *pid);
            let n = annots.len();
            let keep: Vec<Object> = annots
                .into_iter()
                .filter(|a| match doc.dereference(a) {
                    Ok((_, o)) => !mentions(&doc, o, &has, 0),
                    Err(_) => true,
                })
                .collect();
            if keep.len() != n {
                changed += n - keep.len();
                set_page_annots(&mut doc, *pid, keep);
            }
        }
    }

    // Pop-ups of deleted annotations, then what still points at deleted ones.
    let live_set = |doc: &LDoc| -> HashSet<ObjectId> { pages.iter().flat_map(|p| page_annots(doc, *p)).filter_map(|o| o.as_reference().ok()).collect() };
    let live = live_set(&doc);
    for pid in &pages {
        let annots = page_annots(&doc, *pid);
        let n = annots.len();
        let keep: Vec<Object> = annots
            .into_iter()
            .filter(|a| {
                let Ok((_, Object::Dictionary(d))) = doc.dereference(a) else { return true };
                let popup = d.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"Popup").unwrap_or(false);
                !(popup && d.get(b"Parent").and_then(|p| p.as_reference()).map(|p| !live.contains(&p)).unwrap_or(false))
            })
            .collect();
        if keep.len() != n {
            set_page_annots(&mut doc, *pid, keep);
        }
    }
    let live = live_set(&doc);
    for id in &live {
        if let Ok(d) = doc.get_dictionary_mut(*id) {
            for key in [b"Popup".as_slice(), b"IRT"] {
                if d.get(key).and_then(|o| o.as_reference()).map(|r| !live.contains(&r)).unwrap_or(false) {
                    d.remove(key);
                }
            }
        }
    }

    // Form fields whose widgets were deleted, with their values.
    let acro = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok().cloned());
    if let Some(acro) = acro {
        let acro_id = acro.as_reference().ok();
        let fields: Vec<Object> = match acro_id.map(|id| doc.get_dictionary(id)).unwrap_or_else(|| acro.as_dict()) {
            Ok(d) => match d.get(b"Fields").map(|f| doc.dereference(f)) {
                Ok(Ok((_, Object::Array(v)))) => v.clone(),
                _ => Vec::new(),
            },
            Err(_) => Vec::new(),
        };
        let mut kept = HashSet::new();
        let mut left = Vec::new();
        for f in fields {
            let keep = match f.as_reference() {
                Ok(r) => prune_field(&mut doc, r, &live, &mut kept, 0),
                Err(_) => true,
            };
            if keep {
                left.push(f);
            }
        }
        let fix = |d: &mut Dictionary| {
            d.set("Fields", Object::Array(left.clone()));
            if let Ok(Object::Array(co)) = d.get_mut(b"CO") {
                co.retain(|o| o.as_reference().map(|r| kept.contains(&r)).unwrap_or(false));
            }
        };
        match acro_id {
            Some(id) => {
                if let Ok(d) = doc.get_dictionary_mut(id) {
                    fix(d);
                }
            }
            None => {
                if let Ok(Object::Dictionary(d)) = doc.catalog_mut().map(|c| c.get_mut(b"AcroForm")).unwrap_or(Err(lopdf::Error::DictKey("AcroForm".into()))) {
                    fix(d);
                }
            }
        }
    }

    // Any annotation no page shows any more is emptied, in case something
    // else (a structure tree, a reply) still refers to it.
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for id in ids {
        if live.contains(&id) {
            continue;
        }
        if let Some(Object::Dictionary(d)) = doc.objects.get(&id) {
            if is_annot(d) {
                doc.objects.insert(id, Object::Dictionary(Dictionary::new()));
            }
        }
    }

    // Searched text in strings and metadata outside the pages.
    if !terms.is_empty() {
        let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        for id in ids {
            let Some(obj) = doc.objects.get_mut(&id) else { continue };
            // Signature values and page content are not text to edit.
            let skip = match &*obj {
                Object::Dictionary(d) => d.has(b"ByteRange"),
                _ => false,
            };
            if skip {
                continue;
            }
            if let Object::Stream(s) = obj {
                let is_xmp = s.dict.get(b"Type").and_then(|o| o.as_name()).map(|n| n == b"Metadata").unwrap_or(false)
                    || s.dict.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"XML").unwrap_or(false);
                if is_xmp {
                    let text = String::from_utf8_lossy(&stream_bytes(s)).to_string();
                    if has(&text) || has(&xml_unescape(&text)) {
                        s.dict.remove(b"Filter");
                        s.dict.remove(b"DecodeParms");
                        s.set_plain_content(EMPTY_XMP.as_bytes().to_vec());
                        changed += 1;
                    }
                    continue;
                }
            }
            changed += replace_strings(obj, &rep);
        }
        // The trailer's document information may be a direct dictionary.
        if let Ok(info) = doc.trailer.get_mut(b"Info") {
            changed += replace_strings(info, &rep);
        }
    }

    drop_replacement_texts(&mut doc, hidden);
    doc.prune_objects();
    doc.delete_zero_length_streams();
    Ok((write_compact(&mut doc)?, changed))
}

const EMPTY_XMP: &str = "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/><?xpacket end=\"w\"?>";

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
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
            writeln!(out, "{} {} obj", id.0, id.1).map_err(|e| e.to_string())?;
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
        writeln!(out, "{stm_id} 0 obj").map_err(|e| e.to_string())?;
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
    writeln!(out, "{xref_id} 0 obj").map_err(|e| e.to_string())?;
    write_obj(&mut out, &Object::Stream(stream)).map_err(|e| e.to_string())?;
    out.extend_from_slice(b"\nendobj\n");
    write!(out, "startxref\n{xref_offset}\n%%EOF\n").map_err(|e| e.to_string())?;
    Ok(out)
}

/// Every decoded stream and string of a file joined, for leak checks in
/// tests and the redaction report.
pub fn raw_dump(bytes: &[u8]) -> Vec<u8> {
    if nesting_depth(bytes) > MAX_NESTING {
        return bytes.to_vec();
    }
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

    /// Scripts mostly hang on a number that points at a separate object, and
    /// the /T of a form field is its name, not an author.
    #[test]
    fn scrub_finds_scripts_and_files_and_keeps_form_names() {
        use lopdf::dictionary;
        let _g = crate::pdfium::lock();
        let mut l = load(&crate::demo::form_pdf_bytes("Form", &["Full name", "Notes"])).unwrap();
        let page = page_ids(&l)[0];
        let script = |l: &mut LDoc| l.add_object(dictionary! {"S" => "JavaScript", "JS" => text_string("app.alert(4711)")});
        let (a, b, c) = (script(&mut l), script(&mut l), script(&mut l));
        let go = l.add_object(dictionary! {"S" => "GoTo", "D" => vec![page.into(), "Fit".into()], "Next" => a});
        l.catalog_mut().unwrap().set("OpenAction", Object::Reference(go));
        let rect = || Object::Array(vec![10.into(), 10.into(), 30.into(), 30.into()]);
        let spec = l.add_object(dictionary! {"Type" => "Filespec", "F" => text_string("budget-4712.xls")});
        let note = l.add_object(dictionary! {"Type" => "Annot", "Subtype" => "FileAttachment", "Rect" => rect(), "FS" => spec, "T" => text_string("Jane")});
        let link = l.add_object(dictionary! {"Type" => "Annot", "Subtype" => "Link", "Rect" => rect(), "A" => b});
        let mut annots = page_annots(&l, page);
        let field = annots[0].as_reference().unwrap();
        l.get_dictionary_mut(field).unwrap().set("AA", dictionary! {"K" => c});
        annots.extend([Object::from(note), link.into()]);
        set_page_annots(&mut l, page, annots);
        let input = save(&mut l).unwrap();
        let r = privacy_report(&input).unwrap();
        assert!(r.javascript);
        assert_eq!((r.embedded_files, r.annotations_with_authors), (1, 1));

        let all = Scrub { info_and_xmp: true, annotation_authors: true, javascript: true, embedded_files: true, thumbnails: true };
        let out = scrub(&input, all).unwrap();
        let dump = String::from_utf8_lossy(&raw_dump(&out)).to_string();
        assert!(!dump.contains("4711") && !dump.contains("4712") && !dump.contains("Jane"), "{dump}");
        let r = privacy_report(&out).unwrap();
        assert!(!r.javascript);
        assert_eq!((r.embedded_files, r.annotations_with_authors), (0, 0));
        let mut d = crate::pdfium::Document::open(out, "").unwrap();
        let f = crate::pdf::forms::fields(&mut d).into_iter().find(|f| f.name == "full_name").expect("the field keeps its name");
        crate::pdf::forms::set_text(&mut d, 0, f.annot, "Sara").unwrap();
    }

    #[test]
    fn deep_nesting_is_refused_before_parsing() {
        let deep = format!("%PDF-1.7\n1 0 obj\n<< /Deep {}1{} >>\nendobj\n", "[".repeat(5000), "]".repeat(5000));
        assert!(nesting_depth(deep.as_bytes()) >= 5000);
        assert!(load(deep.as_bytes()).is_err());
        // Brackets in strings, comments and streams do not count.
        let s = b"<< /A [1 2] /S ([[[[ \\) (( ))) % [[[[\n>> stream\n[[[[[[[[\nendstream";
        assert_eq!(nesting_depth(s), 2);
        let normal = crate::pdf::testutil::text_pdf(&[&["A [bracket] (x)"]]);
        assert!(nesting_depth(&normal) < 5);
        assert!(load(&normal).is_ok());
    }

    #[test]
    fn garbage_does_not_panic() {
        assert!(load(b"%PDF-1.4\n1 0 obj << /Type /Catalog").is_err());
        assert!(load(b"").is_err());
    }
}
