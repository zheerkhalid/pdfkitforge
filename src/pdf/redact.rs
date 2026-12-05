//! Redaction that removes content, not just covers it.
//!
//! For every marked area:
//! * Characters inside it are deleted from the text. When a text object is
//!   only partly inside, the characters outside are written again as new
//!   text in the same font at the same place, and each one is checked; any
//!   that cannot be rebuilt exactly is left out (more is removed, never less).
//! * Image pixels under it are overwritten with the box colour, so the
//!   picture data itself changes; images entirely inside are deleted.
//! * Shapes entirely inside, and annotations and links touching it, are
//!   deleted.
//! * A filled box is drawn on top.
//!
//! The file is then rewritten from scratch keeping only objects still in use
//! (no earlier revisions or orphaned streams survive), and the result is
//! read back to verify that no character remains inside any box.

use super::{apply, invert, lowlevel};
use crate::pdfium::{Document, ObjKind, PageObject, PdfRect, TextChar};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Characters deleted (the text that was under the boxes).
    pub chars_removed: usize,
    pub removed_text: String,
    /// Characters next to a box written again after their object was split.
    pub chars_rebuilt: usize,
    /// Characters next to a box that could not be rebuilt and were removed too.
    pub chars_lost: usize,
    pub images_changed: usize,
    pub objects_removed: usize,
    pub annots_removed: usize,
    /// Characters still found inside a box after the check (must be 0).
    pub leaks: usize,
}

impl Report {
    fn add(&mut self, o: &Report) {
        self.chars_removed += o.chars_removed;
        if !o.removed_text.is_empty() {
            if !self.removed_text.is_empty() {
                self.removed_text.push(' ');
            }
            self.removed_text.push_str(&o.removed_text);
        }
        self.chars_rebuilt += o.chars_rebuilt;
        self.chars_lost += o.chars_lost;
        self.images_changed += o.images_changed;
        self.objects_removed += o.objects_removed;
        self.annots_removed += o.annots_removed;
        self.leaks += o.leaks;
    }
}

fn char_box(c: &TextChar) -> PdfRect {
    if c.rect.width() > 0.01 && c.rect.height() > 0.01 {
        c.rect
    } else {
        c.loose
    }
}

/// Whether a character counts as under a box: its centre is inside, or a
/// good part of it is covered.
fn hit(b: &PdfRect, rects: &[PdfRect]) -> bool {
    let (cx, cy) = ((b.left + b.right) / 2.0, (b.bottom + b.top) / 2.0);
    rects.iter().any(|r| r.contains_point(cx, cy) || b.covered_by(r) > 0.35)
}

/// Collects all objects of the page; children of form XObjects map to their
/// parent form.
fn walk(objs: Vec<PageObject>, parent: Option<usize>, depth: usize, out: &mut Vec<(PageObject, Option<usize>)>) {
    for o in objs {
        if o.kind() == ObjKind::Form && depth < 8 {
            let kids = o.form_children();
            let me = o.h as usize;
            out.push((o, parent));
            walk(kids, Some(me), depth + 1, out);
        } else {
            out.push((o, parent));
        }
    }
}

/// A surviving stretch of characters of a split text object.
struct RunPlan {
    text: String,
    /// (char, box) per character, for the check.
    chars: Vec<(char, PdfRect, (f32, f32))>,
}

/// Builds a text object for `text` at `origin`, styled like `like`.
fn text_like(doc: &Document, like: &PageObject, text: &str, origin: (f32, f32)) -> Option<PageObject> {
    let font = like.font_handle()?;
    let m = like.matrix().unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let mut t = doc.new_text_like(&font, like.font_size(), text).ok()?;
    t.set_matrix([m[0], m[1], m[2], m[3], origin.0, origin.1]);
    t.set_fill(like.fill().unwrap_or([0, 0, 0, 255]));
    t.set_text_render_mode(like.text_render_mode());
    Some(t)
}

fn index_of(page: &crate::pdfium::Page<'_>, h: usize) -> Option<usize> {
    page.objects().iter().position(|o| o.h as usize == h)
}

/// Checks that each new object shows the expected characters where they
/// were; returns the handles of objects that do not.
fn failed_objects(page: &crate::pdfium::Page<'_>, made: &[(usize, Vec<(char, PdfRect, (f32, f32))>)], rects: &[PdfRect]) -> Result<Vec<usize>, String> {
    let tp = page.text()?;
    let chars = tp.chars();
    let mut found: HashMap<usize, Vec<(char, PdfRect)>> = HashMap::new();
    for (i, c) in chars.iter().enumerate() {
        if let Some(o) = tp.char_object(i) {
            found.entry(o.h as usize).or_default().push((c.ch, char_box(c)));
        }
    }
    let mut bad = Vec::new();
    for (h, want) in made {
        let got = found.get(h).cloned().unwrap_or_default();
        let got: Vec<(char, PdfRect)> = got.into_iter().filter(|(c, _)| !c.is_whitespace()).collect();
        let ok = got.len() == want.len()
            && got.iter().zip(want).all(|((gc, gb), (wc, wb, _))| {
                let (cx, cy) = ((gb.left + gb.right) / 2.0, (gb.bottom + gb.top) / 2.0);
                let grown = PdfRect::new(wb.left - 1.5, wb.bottom - 1.5, wb.right + 1.5, wb.top + 1.5);
                gc == wc && grown.contains_point(cx, cy) && !hit(gb, rects)
            });
        if !ok {
            bad.push(*h);
        }
    }
    Ok(bad)
}

/// Redacts areas on one page. `fill` is the box colour (None: no box, only
/// the removal).
pub fn redact_page(doc: &Document, index: usize, rects: &[PdfRect], fill: Option<[u8; 3]>) -> Result<Report, String> {
    let mut rep = Report::default();
    if rects.is_empty() {
        return Ok(rep);
    }
    let mut page = doc.page(index)?;
    let mut all: Vec<(PageObject, Option<usize>)> = Vec::new();
    walk(page.objects(), None, 0, &mut all);
    let parent_of: HashMap<usize, Option<usize>> = all.iter().map(|(o, p)| (o.h as usize, *p)).collect();
    let by_handle: HashMap<usize, usize> = all.iter().enumerate().map(|(i, (o, _))| (o.h as usize, i)).collect();

    // ---- Text: which objects lose characters, and what survives ------------------
    // object handle -> [(char, box, origin, hit)] in reading order
    let mut per_obj: HashMap<usize, Vec<(char, PdfRect, Option<(f32, f32)>, bool)>> = HashMap::new();
    {
        let tp = page.text()?;
        for (i, c) in tp.chars().iter().enumerate() {
            let Some(obj) = tp.char_object(i) else { continue };
            let b = char_box(c);
            per_obj.entry(obj.h as usize).or_default().push((c.ch, b, tp.char_origin(i), hit(&b, rects)));
        }
    }
    // Top-level object handle -> runs to write in its place.
    let mut replace: HashMap<usize, Vec<RunPlan>> = HashMap::new();
    let mut doomed: Vec<usize> = Vec::new();
    for (h, list) in &per_obj {
        if !list.iter().any(|x| x.3) {
            continue;
        }
        let Some(&idx) = by_handle.get(h) else { continue };
        for (ch, _, _, hit) in list {
            if *hit && !ch.is_whitespace() {
                rep.chars_removed += 1;
                rep.removed_text.push(*ch);
            }
        }
        let in_form = parent_of.get(h).copied().flatten().is_some();
        let mut runs: Vec<RunPlan> = Vec::new();
        let mut open = false;
        for (ch, b, origin, hit) in list {
            if *hit {
                open = false;
                continue;
            }
            let Some(origin) = origin else {
                open = false;
                continue;
            };
            if !open {
                runs.push(RunPlan { text: String::new(), chars: Vec::new() });
                open = true;
            }
            let run = runs.last_mut().expect("run");
            run.text.push(*ch);
            if !ch.is_whitespace() {
                run.chars.push((*ch, *b, *origin));
            }
        }
        runs.retain(|r| !r.chars.is_empty());
        // Trim spaces at the ends of runs (they would shift the start).
        for r in &mut runs {
            let t = r.text.trim().to_string();
            r.text = t;
        }
        if in_form {
            rep.chars_lost += runs.iter().map(|r| r.chars.len()).sum::<usize>();
            doomed.push(idx);
        } else {
            replace.insert(*h, runs);
        }
    }

    // ---- Images, shapes ----------------------------------------------------------
    let mut image_edits: Vec<usize> = Vec::new();
    for (i, (o, parent)) in all.iter().enumerate() {
        let kind = o.kind();
        if !matches!(kind, ObjKind::Image | ObjKind::Path | ObjKind::Shading) {
            continue;
        }
        let Some(b) = o.bounds() else { continue };
        if !rects.iter().any(|r| r.intersects(&b)) {
            continue;
        }
        let inside = rects.iter().any(|r| b.covered_by(r) > 0.98);
        match kind {
            ObjKind::Image if inside || parent.is_some() => doomed.push(i),
            ObjKind::Image => image_edits.push(i),
            _ if inside => doomed.push(i),
            _ => {}
        }
    }
    for &i in &image_edits {
        let obj = &mut all[i].0;
        let (Some(m), Some(mut img)) = (obj.matrix(), obj.image_pixels()) else {
            doomed.push(i);
            continue;
        };
        if invert(m).is_none() {
            doomed.push(i);
            continue;
        }
        let inv = invert(m).expect("checked");
        let (w, h) = (img.width as i64, img.height as i64);
        let color = fill.unwrap_or([0, 0, 0]);
        let mut changed = false;
        for r in rects {
            let corners = [(r.left, r.bottom), (r.right, r.bottom), (r.left, r.top), (r.right, r.top)];
            let uv: Vec<(f32, f32)> = corners.iter().map(|&(x, y)| apply(inv, x, y)).collect();
            let umin = uv.iter().map(|p| p.0).fold(f32::MAX, f32::min);
            let umax = uv.iter().map(|p| p.0).fold(f32::MIN, f32::max);
            let vmin = uv.iter().map(|p| p.1).fold(f32::MAX, f32::min);
            let vmax = uv.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            let x0 = ((umin * w as f32).floor() as i64 - 1).clamp(0, w);
            let x1 = ((umax * w as f32).ceil() as i64 + 1).clamp(0, w);
            let y0 = (((1.0 - vmax) * h as f32).floor() as i64 - 1).clamp(0, h);
            let y1 = (((1.0 - vmin) * h as f32).ceil() as i64 + 1).clamp(0, h);
            // A pixel counts when any part of it touches the box.
            let tol = (m[0].abs() + m[2].abs()) / w as f32 + (m[1].abs() + m[3].abs()) / h as f32;
            for py in y0..y1 {
                for px in x0..x1 {
                    let u = (px as f32 + 0.5) / w as f32;
                    let v = 1.0 - (py as f32 + 0.5) / h as f32;
                    let (x, y) = apply(m, u, v);
                    if x >= r.left - tol && x <= r.right + tol && y >= r.bottom - tol && y <= r.top + tol {
                        let k = ((py * w + px) * 4) as usize;
                        img.pixels[k..k + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            if obj.set_image_pixels(&img).is_ok() {
                rep.images_changed += 1;
            } else {
                doomed.push(i);
            }
        }
    }

    // ---- Changes inside form XObjects (do not move page-level indices) ------------
    doomed.sort_unstable();
    doomed.dedup();
    let mut top_remove: Vec<usize> = Vec::new();
    for &i in doomed.iter().rev() {
        let h = all[i].0.h as usize;
        match parent_of.get(&h).copied().flatten() {
            Some(ph) => {
                let mut form = PageObject::borrowed(all[by_handle[&ph]].0.h);
                if form.form_remove(PageObject::borrowed(all[i].0.h)) {
                    rep.objects_removed += 1;
                }
            }
            None => top_remove.push(h),
        }
    }
    drop(all);

    // ---- Page-level: replace split text in place, remove the rest -----------------
    let top: Vec<usize> = page.objects().iter().map(|o| o.h as usize).collect();
    let mut work: Vec<(usize, usize)> = top
        .iter()
        .enumerate()
        .filter(|(_, h)| replace.contains_key(h) || top_remove.contains(h))
        .map(|(i, h)| (i, *h))
        .collect();
    work.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut made: Vec<(usize, Vec<(char, PdfRect, (f32, f32))>)> = Vec::new();
    for (i, h) in work {
        let original = PageObject::borrowed(top[i] as _);
        let original = PageObject::borrowed(original.h);
        if let Some(runs) = replace.get(&h) {
            // Insert in reverse so they end up in reading order before the original.
            for run in runs.iter().rev() {
                let origin = run.chars[0].2;
                match text_like(doc, &original, &run.text, origin) {
                    Some(t) => {
                        made.push((t.h as usize, run.chars.clone()));
                        page.insert_at(t, i);
                    }
                    None => rep.chars_lost += run.chars.len(),
                }
            }
            let pos = i + runs.len();
            let now = page.objects().into_iter().nth(pos).filter(|o| o.h as usize == h);
            if let Some(o) = now {
                if page.remove(o) {
                    rep.objects_removed += 1;
                }
            } else if let Some(o) = page.objects().into_iter().find(|o| o.h as usize == h) {
                page.remove(o);
                rep.objects_removed += 1;
            }
        } else if page.remove(original) {
            rep.objects_removed += 1;
        }
    }
    page.generate_content()?;

    // ---- Check rebuilt text; fall back to one object per character ----------------
    if !made.is_empty() {
        let bad = failed_objects(&page, &made, rects)?;
        let mut singles: Vec<(usize, Vec<(char, PdfRect, (f32, f32))>)> = Vec::new();
        for h in &bad {
            let Some(i) = index_of(&page, *h) else { continue };
            let chars = made.iter().find(|m| m.0 == *h).map(|m| m.1.clone()).unwrap_or_default();
            let like = PageObject::borrowed(page.objects()[i].h);
            let mut fresh = Vec::new();
            for (ch, b, origin) in &chars {
                match text_like(doc, &like, &ch.to_string(), *origin) {
                    Some(t) => fresh.push((t, (*ch, *b, *origin))),
                    None => rep.chars_lost += 1,
                }
            }
            for (t, info) in fresh.into_iter().rev() {
                singles.push((t.h as usize, vec![info]));
                page.insert_at(t, i);
            }
            if let Some(o) = page.objects().into_iter().find(|o| o.h as usize == *h) {
                page.remove(o);
            }
        }
        page.generate_content()?;
        let good_runs: usize = made.iter().filter(|m| !bad.contains(&m.0)).map(|m| m.1.len()).sum();
        rep.chars_rebuilt += good_runs;
        if !singles.is_empty() {
            let bad2 = failed_objects(&page, &singles, rects)?;
            rep.chars_rebuilt += singles.len() - bad2.len();
            rep.chars_lost += bad2.len();
            for o in page.objects() {
                if bad2.contains(&(o.h as usize)) {
                    page.remove(o);
                }
            }
            page.generate_content()?;
        }
    }

    // ---- Annotations and links ---------------------------------------------------------
    for a in (0..page.annot_count()).rev() {
        let touches = page
            .annot(a)
            .and_then(|an| an.rect())
            .map(|r| rects.iter().any(|x| x.intersects(&r)))
            .unwrap_or(false);
        if touches && page.remove_annot(a) {
            rep.annots_removed += 1;
        }
    }

    // ---- Boxes on top --------------------------------------------------------------------
    if let Some(c) = fill {
        for r in rects {
            let mut b = PageObject::new_rect(*r)?;
            b.set_draw_mode(1, false);
            b.set_fill([c[0], c[1], c[2], 255]);
            page.insert(b);
        }
    }
    page.generate_content()?;
    Ok(rep)
}

/// Redacts marked areas (page, rectangle) of a whole document and returns
/// the new file and a report. The file is rewritten without old revisions
/// and checked. Encrypted files come back without a password.
pub fn redact(bytes: Vec<u8>, password: &str, marks: &[(usize, PdfRect)], fill: Option<[u8; 3]>) -> Result<(Vec<u8>, Report), String> {
    let mut rep = Report::default();
    let doc = Document::open(bytes, password).map_err(|e| e.to_string())?;
    let mut pages: Vec<usize> = marks.iter().map(|m| m.0).collect();
    pages.sort_unstable();
    pages.dedup();
    for &p in &pages {
        let rects: Vec<PdfRect> = marks.iter().filter(|m| m.0 == p).map(|m| m.1).collect();
        let r = redact_page(&doc, p, &rects, fill)?;
        rep.add(&r);
    }
    let saved = doc.save(true)?;
    drop(doc);
    let clean = lowlevel::sanitize(&saved)?;
    // Verify: read the result back.
    let check = Document::open(clean.clone(), "").map_err(|e| format!("The redacted file could not be checked: {e}"))?;
    for &p in &pages {
        let rects: Vec<PdfRect> = marks.iter().filter(|m| m.0 == p).map(|m| m.1).collect();
        let page = check.page(p)?;
        let tp = page.text()?;
        rep.leaks += tp
            .chars()
            .iter()
            .filter(|c| !c.ch.is_whitespace() && hit(&char_box(c), &rects))
            .count();
    }
    if rep.leaks > 0 {
        return Err(format!(
            "Redaction check failed: {} characters were still found under the boxes. Nothing was saved.",
            rep.leaks
        ));
    }
    Ok((clean, rep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, text_pdf};
    use crate::pdfium::lock;

    /// The box around a word of the test page (found with the text layer).
    fn word_rect(bytes: &[u8], page: usize, word: &str) -> PdfRect {
        let doc = Document::open(bytes.to_vec(), "").unwrap();
        let p = doc.page(page).unwrap();
        let tp = p.text().unwrap();
        let chars = tp.chars();
        let s: String = chars.iter().map(|c| c.ch).collect();
        let start = s.chars().collect::<Vec<_>>().windows(word.chars().count()).position(|w| w.iter().collect::<String>() == word).unwrap();
        let mut r = chars[start].rect;
        for c in &chars[start..start + word.chars().count()] {
            r = r.union(&c.rect);
        }
        r
    }

    #[test]
    fn text_under_box_is_gone_and_neighbours_stay() {
        let _g = lock();
        let bytes = text_pdf(&[&["Name: Alice Johnson, account 4111-2222-3333 ok", "Second line stays"], &["Other page"]]);
        let r = word_rect(&bytes, 0, "4111-2222-3333");
        let (out, rep) = redact(bytes.clone(), "", &[(0, r)], Some([0, 0, 0])).unwrap();
        assert_eq!(rep.leaks, 0);
        assert_eq!(rep.removed_text, "4111-2222-3333");
        assert!(rep.chars_rebuilt > 10, "{rep:?}");
        let text = all_text(&out);
        assert!(!text.contains("4111"), "{text}");
        assert!(!text.contains("3333"));
        assert!(text.contains("Alice Johnson"), "{text}");
        assert!(text.contains("Second line stays"));
        assert!(text.contains("Other page"));
        // Not in the raw file either (all streams decoded).
        let raw = lowlevel::raw_dump(&out);
        assert!(!raw.windows(4).any(|w| w == b"4111"));
        assert!(!raw.windows(4).any(|w| w == b"3333"));
        // The original had it in the raw content.
        assert!(lowlevel::raw_dump(&bytes).windows(4).any(|w| w == b"4111"));
    }

    #[test]
    fn image_pixels_under_box_are_replaced() {
        let _g = lock();
        let doc = Document::new().unwrap();
        let mut d = doc;
        d.new_page(0, 400.0, 400.0).unwrap();
        // A white image with a red square in the middle.
        let img = crate::pdfium::Rgba {
            width: 100,
            height: 100,
            pixels: (0..100 * 100)
                .flat_map(|i| {
                    let (x, y) = (i % 100, i / 100);
                    if (40..60).contains(&x) && (40..60).contains(&y) { [255, 0, 0, 255] } else { [255, 255, 255, 255] }
                })
                .collect(),
        };
        {
            let mut obj = d.new_image(&img).unwrap();
            obj.set_matrix([200.0, 0.0, 0.0, 200.0, 100.0, 100.0]);
            let mut p = d.page(0).unwrap();
            p.insert(obj);
            p.generate_content().unwrap();
        }
        let bytes = d.save(false).unwrap();
        drop(d);
        // Box over the red square: page area 180..220.
        let (out, rep) = redact(bytes, "", &[(0, PdfRect::new(175.0, 175.0, 225.0, 225.0))], Some([0, 0, 0])).unwrap();
        assert_eq!(rep.images_changed, 1);
        let doc = Document::open(out, "").unwrap();
        let page = doc.page(0).unwrap();
        let obj = page.objects().into_iter().find(|o| o.kind() == ObjKind::Image).unwrap();
        let px = obj.image_pixels().unwrap();
        let reds = px.pixels.chunks(4).filter(|p| p[0] > 200 && p[1] < 50).count();
        assert_eq!(reds, 0, "red pixels remain in the image data");
        let whites = px.pixels.chunks(4).filter(|p| p[0] > 200 && p[1] > 200).count();
        assert!(whites > 8000);
    }

    #[test]
    fn empty_marks_change_nothing_material() {
        let _g = lock();
        let bytes = text_pdf(&[&["Keep me"]]);
        let (out, rep) = redact(bytes, "", &[(0, PdfRect::new(400.0, 10.0, 500.0, 20.0))], Some([0, 0, 0])).unwrap();
        assert_eq!(rep.chars_removed, 0);
        assert!(all_text(&out).contains("Keep me"));
    }
}
