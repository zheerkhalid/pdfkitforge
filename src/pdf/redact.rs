//! Redaction that removes content, not just covers it.
//!
//! For every marked area:
//! * Every character whose glyph box touches the area is deleted from the
//!   text (not only those mostly inside). When a text object is only partly
//!   inside, the characters outside are written again as new text in the
//!   same font at the same place, and each one is checked; any that cannot
//!   be rebuilt exactly is left out (more is removed, never less). Text
//!   objects that touch the area but whose characters cannot be read are
//!   removed whole.
//! * Drawings (paths) entirely inside are deleted. Drawings partly inside,
//!   such as text drawn as outlines, table lines or a background, are
//!   rebuilt without the part under the area (see [`super::clip`]): filled
//!   shapes are cut exactly at the edge of the area and lines are cut where
//!   their stroke would reach into it. Drawings inside form XObjects that
//!   touch the area, and drawings that cannot be cut safely, are removed.
//! * Image pixels under it are overwritten with the box colour (white when
//!   there is no box) in the image data itself, transparency masks
//!   included; images entirely inside, or inside form XObjects, are deleted.
//! * Annotations, links and form fields touching it are deleted, together
//!   with what still pointed at them (field values, pop-ups, replies).
//! * A filled box is drawn on top.
//!
//! The file is then rewritten from scratch keeping only objects still in use
//! (no earlier revisions, orphaned streams, page thumbnails or private
//! application data survive). Text marked by searching is also replaced in
//! the document information, bookmarks, comments and other strings, and
//! XMP metadata that contains it is dropped. Finally the result is read back
//! to verify that no character remains inside any box.

use super::clip::{self, Cmd, Convex, Sub, P};
use super::{apply, concat, invert, lowlevel, search};
use crate::pdfium::{ffi, Document, ObjKind, PageObject, PathSeg, PdfRect, TextChar};
use std::collections::HashMap;

/// A new text object (its handle) and the characters it should show:
/// (character, box, origin).
type MadeObject = (usize, Vec<(char, PdfRect, (f32, f32))>);
/// A character of a text object: (character, box, origin, inside a mark).
type ObjChar = (char, PdfRect, Option<(f32, f32)>, bool);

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
    /// Drawings rebuilt without the part under a box.
    pub paths_cut: usize,
    pub annots_removed: usize,
    /// Strings outside the pages (information, bookmarks, comments…) in
    /// which searched text was replaced, plus metadata streams dropped.
    pub metadata_scrubbed: usize,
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
        self.paths_cut += o.paths_cut;
        self.annots_removed += o.annots_removed;
        self.metadata_scrubbed += o.metadata_scrubbed;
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

/// Whether two boxes share some area (more than a hair).
fn overlaps(a: &PdfRect, b: &PdfRect) -> bool {
    const EPS: f32 = 0.01;
    a.right.min(b.right) - a.left.max(b.left) > EPS && a.top.min(b.top) - a.bottom.max(b.bottom) > EPS
}

/// Whether a character counts as under a box: any part of its glyph box is
/// inside one (a box with no size counts by its centre).
fn hit(b: &PdfRect, rects: &[PdfRect]) -> bool {
    if b.width() <= 0.01 || b.height() <= 0.01 {
        let (cx, cy) = ((b.left + b.right) / 2.0, (b.bottom + b.top) / 2.0);
        return rects.iter().any(|r| r.contains_point(cx, cy));
    }
    rects.iter().any(|r| overlaps(b, r))
}

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// One object of the page or of a form XObject on it.
struct Item {
    obj: PageObject,
    /// The form XObject it belongs to (handle), if any.
    parent: Option<usize>,
    /// Maps the object's coordinates (those of its form) to the page.
    to_page: [f32; 6],
}

/// Collects all objects of the page; children of form XObjects map to their
/// parent form.
fn walk(objs: Vec<PageObject>, parent: Option<usize>, to_page: [f32; 6], depth: usize, out: &mut Vec<Item>) {
    for o in objs {
        if o.kind() == ObjKind::Form && depth < 8 {
            let kids = o.form_children();
            let me = o.h as usize;
            let inner = concat(o.matrix().unwrap_or(IDENTITY), to_page);
            out.push(Item { obj: o, parent, to_page });
            walk(kids, Some(me), inner, depth + 1, out);
        } else {
            out.push(Item { obj: o, parent, to_page });
        }
    }
}

fn map_rect(m: [f32; 6], r: &PdfRect) -> PdfRect {
    let pts = [(r.left, r.bottom), (r.right, r.bottom), (r.left, r.top), (r.right, r.top)].map(|(x, y)| apply(m, x, y));
    let xs = pts.iter().map(|p| p.0);
    let ys = pts.iter().map(|p| p.1);
    PdfRect::new(
        xs.clone().fold(f32::MAX, f32::min),
        ys.clone().fold(f32::MAX, f32::min),
        xs.fold(f32::MIN, f32::max),
        ys.fold(f32::MIN, f32::max),
    )
}

/// The object's bounding box on the page.
fn page_bounds(it: &Item) -> Option<PdfRect> {
    let b = it.obj.bounds()?;
    Some(if it.parent.is_some() { map_rect(it.to_page, &b) } else { b })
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
    let m = like.matrix().unwrap_or(IDENTITY);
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
fn failed_objects(page: &crate::pdfium::Page<'_>, made: &[MadeObject], rects: &[PdfRect]) -> Result<Vec<usize>, String> {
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

// ---- Drawings -----------------------------------------------------------------------

/// What to do with a drawing that touches a box.
enum PathFix {
    Keep,
    Remove,
    /// Replace by these new objects (cut copies), in this order.
    Replace(Vec<PageObject>),
}

/// The subpaths of a path; `None` when the segments make no sense.
fn subs_of(segs: &[PathSeg]) -> Option<Vec<Sub>> {
    let mut subs = Vec::new();
    let mut cur: Option<Sub> = None;
    let mut start: P = (0.0, 0.0);
    let mut i = 0;
    while i < segs.len() {
        let s = segs[i];
        let close;
        match s.kind {
            ffi::SEGMENT_MOVETO => {
                if let Some(c) = cur.take() {
                    subs.push(c);
                }
                start = (s.x, s.y);
                cur = Some(Sub { cmds: vec![Cmd::M(start)], closed: false });
                close = s.close;
                i += 1;
            }
            ffi::SEGMENT_LINETO => {
                cur.get_or_insert_with(|| Sub { cmds: vec![Cmd::M(start)], closed: false }).cmds.push(Cmd::L((s.x, s.y)));
                close = s.close;
                i += 1;
            }
            ffi::SEGMENT_BEZIERTO => {
                let (b, c) = (segs.get(i + 1)?, segs.get(i + 2)?);
                if b.kind != ffi::SEGMENT_BEZIERTO || c.kind != ffi::SEGMENT_BEZIERTO {
                    return None;
                }
                cur.get_or_insert_with(|| Sub { cmds: vec![Cmd::M(start)], closed: false })
                    .cmds
                    .push(Cmd::C((s.x, s.y), (b.x, b.y), (c.x, c.y)));
                close = c.close;
                i += 3;
            }
            _ => return None,
        }
        if close {
            if let Some(mut c) = cur.take() {
                c.closed = true;
                subs.push(c);
            }
        }
    }
    if let Some(c) = cur {
        subs.push(c);
    }
    Some(subs)
}

/// Smallest and largest scale factor of a matrix.
fn scales(m: [f32; 6]) -> (f32, f32) {
    let s = m[0] * m[0] + m[1] * m[1] + m[2] * m[2] + m[3] * m[3];
    let det = m[0] * m[3] - m[1] * m[2];
    let root = (s * s - 4.0 * det * det).max(0.0).sqrt();
    (((s - root) / 2.0).max(0.0).sqrt(), ((s + root) / 2.0).sqrt())
}

/// A new path made of `subs` (with their own curves and closing) and of
/// polylines `extra` (closed or open).
fn build_path(subs: &[Sub], extra: &[Vec<P>], extra_closed: bool) -> Option<PageObject> {
    let mut obj: Option<PageObject> = None;
    fn move_to(obj: &mut Option<PageObject>, p: P) {
        match obj {
            Some(o) => o.move_to(p.0, p.1),
            None => *obj = PageObject::new_path(p.0, p.1).ok(),
        }
    }
    for s in subs {
        for c in &s.cmds {
            match *c {
                Cmd::M(p) => move_to(&mut obj, p),
                Cmd::L(p) => {
                    if let Some(o) = &mut obj {
                        o.line_to(p.0, p.1)
                    }
                }
                Cmd::C(a, b, p) => {
                    if let Some(o) = &mut obj {
                        o.bezier_to(a.0, a.1, b.0, b.1, p.0, p.1)
                    }
                }
            }
        }
        if s.closed {
            if let Some(o) = &mut obj {
                o.close_path();
            }
        }
    }
    for pl in extra {
        let Some(first) = pl.first() else { continue };
        move_to(&mut obj, *first);
        if let Some(o) = &mut obj {
            for p in &pl[1..] {
                o.line_to(p.0, p.1);
            }
            if extra_closed {
                o.close_path();
            }
        }
    }
    obj
}

/// Cuts the parts of a page-level drawing under the boxes out of it.
fn fix_path(obj: &PageObject, rects: &[PdfRect]) -> PathFix {
    let Some(m) = obj.matrix() else { return PathFix::Remove };
    let Some(inv) = invert(m) else { return PathFix::Remove };
    let (smin, smax) = scales(m);
    if smin < 1e-6 {
        return PathFix::Remove;
    }
    let Some(subs) = subs_of(&obj.path_segments()) else { return PathFix::Remove };
    if subs.is_empty() {
        return PathFix::Remove;
    }
    let (fill_mode, stroked) = obj.draw_mode();
    if fill_mode == 0 && !stroked {
        return PathFix::Remove;
    }
    // The boxes in the drawing's own coordinates.
    let mut quads = Vec::new();
    for r in rects {
        let pts: Vec<P> = [(r.left, r.bottom), (r.right, r.bottom), (r.right, r.top), (r.left, r.top)].iter().map(|&(x, y)| apply(inv, x, y)).collect();
        match Convex::from_points(&pts) {
            Some(q) => quads.push(q),
            None => return PathFix::Remove,
        }
    }
    // Margins in page points, converted to the drawing's units.
    let margin = 0.35 / smin;
    let tol = 0.05 / smax;
    // A clip on the drawing must stay in force on the cut copies; only
    // convex clips (rectangles, the usual case) can be carried over.
    let Some(clip_paths) = obj.clip_paths() else { return PathFix::Remove };
    let all_pts: Vec<P> = subs.iter().flat_map(|s| s.points()).collect();
    let mut clips: Vec<Convex> = Vec::new();
    for cp in &clip_paths {
        let Some(csubs) = subs_of(cp) else { return PathFix::Remove };
        if csubs.len() != 1 {
            return PathFix::Remove;
        }
        let poly: Vec<P> = csubs[0].flatten(0.05).into_iter().map(|(x, y)| apply(inv, x, y)).collect();
        let Some(c) = Convex::from_points(&poly) else { return PathFix::Remove };
        let grown = c.grow(margin);
        if !all_pts.iter().all(|&p| grown.contains(p)) {
            clips.push(c);
        }
    }

    // Filled area.
    let fq: Vec<Convex> = quads.iter().map(|q| q.grow(margin)).collect();
    let mut fill_keep: Vec<Sub> = Vec::new();
    let mut fill_polys: Vec<Vec<P>> = Vec::new();
    let mut changed = false;
    if fill_mode != 0 {
        for s in &subs {
            let Some(b) = clip::bbox(&s.points()) else { continue };
            if clips.is_empty() && !fq.iter().any(|q| clip::boxes_meet(b, q.bbox())) {
                fill_keep.push(s.clone());
                continue;
            }
            let mut polys = vec![s.flatten(tol)];
            let mut touched = !clips.is_empty();
            for q in &fq {
                let mut next = Vec::new();
                for p in polys {
                    if clip::touches(&p, q) {
                        touched = true;
                        next.extend(clip::subtract(&p, q));
                    } else {
                        next.push(p);
                    }
                }
                polys = next;
            }
            if !touched {
                fill_keep.push(s.clone());
                continue;
            }
            for c in &clips {
                polys = polys.iter().filter_map(|p| clip::intersect(p, c)).collect();
            }
            changed = true;
            fill_polys.extend(polys);
        }
    }

    // Stroked lines.
    let mut stroke_keep: Vec<Sub> = Vec::new();
    let mut stroke_lines: Vec<Vec<P>> = Vec::new();
    let (scolor, swidth) = obj.stroke().unwrap_or(([0, 0, 0, 255], 1.0));
    let (join, cap) = obj.line_style();
    if stroked {
        let hw = (swidth / 2.0).max(0.5 / smin);
        let sq: Vec<Convex> = quads.iter().map(|q| q.grow(1.5 * hw + margin)).collect();
        let tq: Vec<Convex> = fq.clone();
        let reach = if join == 0 { 10.0 * hw } else { 1.5 * hw } + margin;
        for s in &subs {
            let Some(b) = clip::bbox(&s.points()) else { continue };
            let b = [b[0] - reach, b[1] - reach, b[2] + reach, b[3] + reach];
            if clips.is_empty() && !quads.iter().any(|q| clip::boxes_meet(b, q.bbox())) {
                stroke_keep.push(s.clone());
                continue;
            }
            let mut pl = s.flatten(tol);
            if s.closed && pl.len() > 1 {
                pl.push(pl[0]);
            }
            let mut pieces = vec![pl.clone()];
            let mut cut_any = false;
            for q in &sq {
                let mut next = Vec::new();
                for p in &pieces {
                    let (parts, cut) = clip::cut_polyline(p, q);
                    cut_any |= cut;
                    next.extend(parts);
                }
                pieces = next;
            }
            for c in &clips {
                let mut next = Vec::new();
                for p in &pieces {
                    let (parts, cut) = clip::keep_inside(p, c);
                    cut_any |= cut;
                    next.extend(parts);
                }
                pieces = next;
            }
            if join == 0 {
                for q in &tq {
                    let mut next = Vec::new();
                    for p in &pieces {
                        let (parts, split) = clip::split_at_miters(p, hw, q);
                        cut_any |= split;
                        next.extend(parts);
                    }
                    pieces = next;
                }
                // The corner where a closed outline meets itself.
                if s.closed && !cut_any && pl.len() >= 4 {
                    let n = pl.len();
                    if let Some(tip) = clip::miter_tip(pl[n - 2], pl[0], pl[1], hw) {
                        if tq.iter().any(|q| q.contains(tip)) {
                            cut_any = true;
                        }
                    }
                }
            }
            if cut_any {
                changed = true;
                stroke_lines.extend(pieces);
            } else {
                stroke_keep.push(s.clone());
            }
        }
    }
    if !changed {
        return PathFix::Keep;
    }
    let mut out = Vec::new();
    if fill_mode != 0 {
        if let Some(mut o) = build_path(&fill_keep, &fill_polys, true) {
            o.set_draw_mode(fill_mode, false);
            o.set_fill(obj.fill().unwrap_or([0, 0, 0, 255]));
            o.set_matrix(m);
            out.push(o);
        }
    }
    if stroked {
        if let Some(mut o) = build_path(&stroke_keep, &stroke_lines, false) {
            o.set_draw_mode(0, true);
            o.set_stroke_style(scolor, swidth, join, cap);
            let (dash, phase) = obj.dash();
            o.set_dash(&dash, phase);
            o.set_matrix(m);
            out.push(o);
        }
    }
    PathFix::Replace(out)
}

// ---- Images -------------------------------------------------------------------------

/// Overwrites the pixels of an image under the boxes. `m`: image space to
/// page. Returns whether any pixel changed.
fn paint_pixels(img: &mut crate::pdfium::Rgba, m: [f32; 6], rects: &[PdfRect], color: [u8; 3]) -> bool {
    let Some(inv) = invert(m) else { return false };
    let (w, h) = (img.width as i64, img.height as i64);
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
    changed
}

/// What happens to a page-level object.
enum Fix {
    /// A text object split into the runs that survive.
    Runs(Vec<RunPlan>),
    /// Replaced by new objects.
    Objects(Vec<PageObject>),
    Remove,
}

/// Moves the content of form XObjects that touch a box onto the page
/// itself (same place, same clipping), so that it can be cut like any other
/// content: PDFium does not write changes made inside a form XObject back
/// into it. Returns how many forms were opened up.
fn open_forms(page: &mut crate::pdfium::Page<'_>, rects: &[PdfRect]) -> usize {
    let mut n = 0;
    while n < 256 {
        let objs = page.objects();
        let target = objs.iter().position(|o| o.kind() == ObjKind::Form && o.bounds().map(|b| rects.iter().any(|r| overlaps(r, &b))).unwrap_or(false));
        let Some(idx) = target else { break };
        let mut form = PageObject::borrowed(objs[idx].h);
        let m = form.matrix().unwrap_or(IDENTITY).map(|v| v as f64);
        let mut taken = Vec::new();
        for kid in form.form_children() {
            match form.form_take(kid) {
                Some(mut o) => {
                    o.transform(m);
                    o.transform_clip(m);
                    taken.push(o);
                }
                None => return n,
            }
        }
        for (j, o) in taken.into_iter().enumerate() {
            page.insert_at(o, idx + 1 + j);
        }
        page.remove(form);
        n += 1;
    }
    n
}

/// Redacts areas on one page. `fill` is the box colour (None: no box, only
/// the removal).
pub fn redact_page(doc: &Document, index: usize, rects: &[PdfRect], fill: Option<[u8; 3]>) -> Result<Report, String> {
    redact_page_inner(doc, index, rects, fill, &mut lowlevel::Hidden::default())
}

/// Marked-content properties that describe content in words.
const DESCRIPTIONS: [&str; 3] = ["ActualText", "Alt", "E"];

fn redact_page_inner(doc: &Document, index: usize, rects: &[PdfRect], fill: Option<[u8; 3]>, hidden: &mut lowlevel::Hidden) -> Result<Report, String> {
    let mut rep = Report::default();
    if rects.is_empty() {
        return Ok(rep);
    }
    let mut page = doc.page(index)?;
    if open_forms(&mut page, rects) > 0 {
        page.generate_content()?;
    }
    let mut all: Vec<Item> = Vec::new();
    walk(page.objects(), None, IDENTITY, 0, &mut all);
    let by_handle: HashMap<usize, usize> = all.iter().enumerate().map(|(i, it)| (it.obj.h as usize, i)).collect();

    // ---- Text: which objects lose characters, and what survives ------------------
    // object handle -> [(char, box, origin, hit)] in reading order
    let mut per_obj: HashMap<usize, Vec<ObjChar>> = HashMap::new();
    {
        let tp = page.text()?;
        for (i, c) in tp.chars().iter().enumerate() {
            let Some(obj) = tp.char_object(i) else { continue };
            let b = char_box(c);
            per_obj.entry(obj.h as usize).or_default().push((c.ch, b, tp.char_origin(i), hit(&b, rects)));
        }
    }
    let mut fixes: HashMap<usize, Fix> = HashMap::new();
    // Objects inside form XObjects to delete (indices into `all`).
    let mut in_forms: Vec<usize> = Vec::new();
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
        if all[idx].parent.is_some() {
            rep.chars_lost += runs.iter().map(|r| r.chars.len()).sum::<usize>();
            in_forms.push(idx);
        } else {
            fixes.insert(*h, Fix::Runs(runs));
        }
    }

    // ---- Other objects touching a box ---------------------------------------------
    let mut image_edits: Vec<usize> = Vec::new();
    for (i, it) in all.iter().enumerate() {
        let kind = it.obj.kind();
        if matches!(kind, ObjKind::Form) {
            continue;
        }
        let Some(b) = page_bounds(it) else { continue };
        if !rects.iter().any(|r| overlaps(r, &b)) {
            continue;
        }
        let inside = rects.iter().any(|r| b.covered_by(r) > 0.999);
        let h = it.obj.h as usize;
        let nested = it.parent.is_some();
        match kind {
            // Text with characters was handled above; text whose characters
            // cannot be read is removed whole.
            ObjKind::Text if per_obj.contains_key(&h) => {}
            ObjKind::Image if !inside && !nested => image_edits.push(i),
            ObjKind::Path if !inside && !nested => match fix_path(&it.obj, rects) {
                PathFix::Keep => {}
                PathFix::Remove => {
                    fixes.insert(h, Fix::Remove);
                }
                PathFix::Replace(objs) => {
                    rep.paths_cut += 1;
                    fixes.insert(h, Fix::Objects(objs));
                }
            },
            // Shadings fill an area with a smooth colour ramp; they carry no
            // detail of their own and are kept unless entirely inside.
            ObjKind::Shading if !inside => {}
            _ if nested => in_forms.push(i),
            _ => {
                fixes.insert(h, Fix::Remove);
            }
        }
    }
    // What describes the content about to change (replacement texts, ids
    // tying it to the structure tree) must go with it.
    for (i, it) in all.iter().enumerate() {
        let h = it.obj.h as usize;
        if fixes.contains_key(&h) || in_forms.contains(&i) || image_edits.contains(&i) {
            for key in DESCRIPTIONS {
                hidden.strings.extend(it.obj.mark_strings(key));
            }
            let id = it.obj.marked_content_id();
            if id >= 0 && it.parent.is_none() {
                hidden.mcids.entry(index).or_default().insert(id);
            }
        }
    }
    let color = fill.unwrap_or([255, 255, 255]);
    for &i in &image_edits {
        let h = all[i].obj.h as usize;
        let Some(m) = all[i].obj.matrix() else {
            fixes.insert(h, Fix::Remove);
            continue;
        };
        // Keep transparency (soft masks, stencil masks) when there is any:
        // the mask is rebuilt from the alpha, so its pixels change too.
        let with_alpha = all[i].obj.image_pixels_with_alpha(doc, &page).filter(|img| img.pixels.as_chunks::<4>().0.iter().any(|p| p[3] < 255));
        let Some(mut img) = with_alpha.or_else(|| all[i].obj.image_pixels()) else {
            fixes.insert(h, Fix::Remove);
            continue;
        };
        if paint_pixels(&mut img, m, rects, color) {
            if all[i].obj.set_image_pixels(&img).is_ok() {
                rep.images_changed += 1;
            } else {
                fixes.insert(h, Fix::Remove);
            }
        }
    }

    // ---- Changes inside form XObjects (do not move page-level indices) ------------
    in_forms.sort_unstable();
    in_forms.dedup();
    for &i in in_forms.iter().rev() {
        let Some(ph) = all[i].parent else { continue };
        let mut form = PageObject::borrowed(all[by_handle[&ph]].obj.h);
        if form.form_remove(PageObject::borrowed(all[i].obj.h)) {
            rep.objects_removed += 1;
        }
    }
    drop(all);

    // ---- Page-level: replace in place, remove the rest -----------------------------
    let top: Vec<usize> = page.objects().iter().map(|o| o.h as usize).collect();
    let mut work: Vec<(usize, usize)> = top.iter().enumerate().filter(|(_, h)| fixes.contains_key(h)).map(|(i, h)| (i, *h)).collect();
    work.sort_unstable_by_key(|w| std::cmp::Reverse(w.0));
    let mut made: Vec<MadeObject> = Vec::new();
    for (i, h) in work {
        let original = PageObject::borrowed(top[i] as _);
        let inserted = match fixes.remove(&h) {
            Some(Fix::Runs(runs)) => {
                // Insert in reverse so they end up in reading order before the original.
                let mut n = 0;
                for run in runs.iter().rev() {
                    let origin = run.chars[0].2;
                    match text_like(doc, &original, &run.text, origin) {
                        Some(t) => {
                            made.push((t.h as usize, run.chars.clone()));
                            page.insert_at(t, i);
                            n += 1;
                        }
                        None => rep.chars_lost += run.chars.len(),
                    }
                }
                n
            }
            Some(Fix::Objects(objs)) => {
                let n = objs.len();
                for o in objs.into_iter().rev() {
                    page.insert_at(o, i);
                }
                n
            }
            Some(Fix::Remove) | None => 0,
        };
        let now = page.objects().into_iter().nth(i + inserted).filter(|o| o.h as usize == h);
        let target = now.or_else(|| page.objects().into_iter().find(|o| o.h as usize == h));
        if let Some(o) = target {
            if page.remove(o) {
                rep.objects_removed += 1;
            }
        }
    }
    page.generate_content()?;

    // ---- Check rebuilt text; fall back to one object per character ----------------
    if !made.is_empty() {
        let bad = failed_objects(&page, &made, rects)?;
        let mut singles: Vec<MadeObject> = Vec::new();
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

    // ---- Annotations, links and form fields ----------------------------------------------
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

    // ---- Descriptions shared with removed content ----------------------------------------
    if !hidden.strings.is_empty() {
        for mut o in page.objects() {
            for key in DESCRIPTIONS {
                o.remove_mark_strings(key, &hidden.strings);
            }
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
    redact_with_terms(bytes, password, marks, fill, &[])
}

/// [`redact`], and also replaces `terms` (text that was marked by searching)
/// wherever it appears outside the page content: document information and
/// XMP metadata, bookmarks, comments, form values and other strings.
pub fn redact_with_terms(
    bytes: Vec<u8>,
    password: &str,
    marks: &[(usize, PdfRect)],
    fill: Option<[u8; 3]>,
    terms: &[(String, search::Options)],
) -> Result<(Vec<u8>, Report), String> {
    let mut rep = Report::default();
    let doc = Document::open(bytes, password).map_err(|e| e.to_string())?;
    let mut pages: Vec<usize> = marks.iter().map(|m| m.0).filter(|&p| p < doc.page_count()).collect();
    pages.sort_unstable();
    pages.dedup();
    let mut hidden = lowlevel::Hidden::default();
    for &p in &pages {
        let rects: Vec<PdfRect> = marks.iter().filter(|m| m.0 == p).map(|m| m.1).collect();
        let r = redact_page_inner(&doc, p, &rects, fill, &mut hidden)?;
        rep.add(&r);
    }
    let saved = doc.save(true)?;
    drop(doc);
    let (clean, scrubbed) = lowlevel::clean_after_redaction(&saved, terms, &hidden)?;
    rep.metadata_scrubbed = scrubbed;
    // Verify: read the result back.
    let check = Document::open(clean.clone(), "").map_err(|e| format!("The redacted file could not be checked: {e}"))?;
    for &p in &pages {
        let rects: Vec<PdfRect> = marks.iter().filter(|m| m.0 == p).map(|m| m.1).collect();
        let page = check.page(p)?;
        let tp = page.text()?;
        rep.leaks += tp.chars().iter().filter(|c| !c.ch.is_whitespace() && hit(&char_box(c), &rects)).count();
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

    // ---- Regression tests: everything inside the area goes ------------------------

    /// A PDF from raw object bodies (object 1 is the catalog).
    fn raw_pdf(objs: &[String]) -> Vec<u8> {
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
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    fn stream(dict: &str, data: &[u8]) -> String {
        // Binary data is written as hex so the builder stays text.
        if data.iter().all(|b| b.is_ascii() && *b != 0) {
            format!("<< {dict} /Length {} >>\nstream\n{}\nendstream", data.len(), String::from_utf8_lossy(data))
        } else {
            let hex: String = data.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
            format!("<< {dict} /Filter /ASCIIHexDecode /Length {} >>\nstream\n{hex}\nendstream", hex.len())
        }
    }

    /// One Letter page with `content`, resources and annotations given.
    fn page_pdf(content: &str, resources: &str, extra: &[String], annots: &str, catalog_extra: &str) -> Vec<u8> {
        let mut objs = vec![
            format!("<< /Type /Catalog /Pages 2 0 R {catalog_extra} >>"),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> {resources} >> /Contents 4 0 R {annots} >>"),
            stream("", content.as_bytes()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        ];
        objs.extend(extra.iter().cloned());
        raw_pdf(&objs)
    }

    const SCALE: f32 = 3.0;

    fn render(bytes: &[u8]) -> crate::pdfium::Rgba {
        let doc = Document::open(bytes.to_vec(), "").unwrap();
        let page = doc.page(0).unwrap();
        page.render(&crate::pdfium::RenderRequest { scale: SCALE, region: None, opts: Default::default() }).unwrap()
    }

    /// The pixels inside a page rectangle, one device pixel in from its edge.
    fn pixels_in(img: &crate::pdfium::Rgba, r: PdfRect) -> Vec<[u8; 3]> {
        let h = img.height as f32 / SCALE;
        let x0 = (r.left * SCALE + 1.0).ceil().max(0.0) as u32;
        let x1 = (r.right * SCALE - 1.0).floor().min(img.width as f32) as u32;
        let y0 = ((h - r.top) * SCALE + 1.0).ceil().max(0.0) as u32;
        let y1 = ((h - r.bottom) * SCALE - 1.0).floor().min(img.height as f32) as u32;
        let mut out = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let k = ((y * img.width + x) * 4) as usize;
                out.push([img.pixels[k], img.pixels[k + 1], img.pixels[k + 2]]);
            }
        }
        out
    }

    /// Pixels in the area that are not the expected colour (±12).
    fn off_color(img: &crate::pdfium::Rgba, r: PdfRect, want: [u8; 3]) -> usize {
        pixels_in(img, r).iter().filter(|p| p.iter().zip(want).any(|(a, b)| (*a as i32 - b as i32).abs() > 12)).count()
    }

    fn pixel(img: &crate::pdfium::Rgba, x: f32, y: f32) -> [u8; 3] {
        let h = img.height as f32 / SCALE;
        let (px, py) = ((x * SCALE) as u32, ((h - y) * SCALE) as u32);
        let k = ((py * img.width + px) * 4) as usize;
        [img.pixels[k], img.pixels[k + 1], img.pixels[k + 2]]
    }

    fn raw_has(bytes: &[u8], needle: &str) -> bool {
        let raw = lowlevel::raw_dump(bytes);
        let lower: Vec<u8> = raw.iter().map(|b| b.to_ascii_lowercase()).collect();
        let n = needle.to_ascii_lowercase();
        let utf16: Vec<u8> = needle.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
        lower.windows(n.len()).any(|w| w == n.as_bytes()) || raw.windows(utf16.len()).any(|w| w == utf16.as_slice())
    }

    #[test]
    fn glyphs_only_touching_the_area_are_removed_whole() {
        let _g = lock();
        let bytes = text_pdf(&[&["ABCDEFGH"]]);
        let d = word_rect(&bytes, 0, "D");
        // Only the right fifth of the D: its centre is outside.
        let r = PdfRect::new(d.right - d.width() * 0.2, d.bottom - 2.0, d.right + 30.0, d.top + 2.0);
        let e = word_rect(&bytes, 0, "E");
        assert!(e.right < r.right, "the box reaches past E");
        let (out, rep) = redact(bytes, "", &[(0, r)], None).unwrap();
        let text = all_text(&out);
        assert!(!text.contains('D'), "{text}");
        assert!(text.starts_with("ABC"), "{text}");
        assert_eq!(rep.leaks, 0);
        // Rendered: nothing at all is left inside the area (no box drawn).
        let img = render(&out);
        assert_eq!(off_color(&img, r, [255, 255, 255]), 0);
    }

    #[test]
    fn text_drawn_as_outlines_is_cut_out() {
        // The compare demo: a word added with "add text" (outlines plus an
        // invisible text layer) is redacted; no part of its letters may stay.
        let _g = lock();
        let doc = Document::open(text_pdf(&[&[]]), "").unwrap();
        {
            let mut p = doc.page(0).unwrap();
            let style = crate::pdf::TextStyle { size: 14.0, ..Default::default() };
            crate::pdf::add_text(&doc, &mut p, "Delivery takes two days from now", 72.0, 700.0, &style, true).unwrap();
            p.generate_content().unwrap();
        }
        let bytes = doc.save(false).unwrap();
        drop(doc);
        let r = word_rect(&bytes, 0, "two days");
        let r = PdfRect::new(r.left - 1.0, r.bottom - 1.0, r.right + 1.0, r.top + 1.0);
        let before = render(&bytes);
        assert!(off_color(&before, r, [255, 255, 255]) > 50, "the test text is not drawn");
        let (out, rep) = redact(bytes, "", &[(0, r)], None).unwrap();
        assert!(rep.paths_cut >= 1, "{rep:?}");
        let text = all_text(&out);
        assert!(!text.contains("two") && !text.contains("days"), "{text}");
        assert!(text.contains("Delivery") && text.contains("from now"), "{text}");
        let img = render(&out);
        assert_eq!(off_color(&img, r, [255, 255, 255]), 0, "parts of the letters are still drawn");
        // The words on both sides are still drawn.
        let left = PdfRect::new(r.left - 40.0, r.bottom, r.left - 5.0, r.top);
        let right = PdfRect::new(r.right + 5.0, r.bottom, r.right + 40.0, r.top);
        assert!(off_color(&img, left, [255, 255, 255]) > 30);
        assert!(off_color(&img, right, [255, 255, 255]) > 30);
    }

    #[test]
    fn drawings_are_cut_at_the_area_edges() {
        let _g = lock();
        let content = "\
            0.8 0.9 1 rg 20 20 572 752 re f\n\
            1 0 0 RG 6 w 50 400 m 560 400 l S\n\
            0 0.5 0 rg 300 380 m 340 380 340 440 300 440 c 260 440 260 380 300 380 c f\n\
            0 0 1 RG 3 w 0 j 100 300 m 200 330 l 300 300 l S\n\
            q 400 100 100 100 re W n 0.5 0 0.5 rg 0 0 612 792 re f Q\n";
        let bytes = page_pdf(content, "", &[], "", "");
        let area = PdfRect::new(280.0, 320.0, 330.0, 460.0);
        let area2 = PdfRect::new(420.0, 120.0, 450.0, 150.0);
        let (out, rep) = redact(bytes, "", &[(0, area), (0, area2)], None).unwrap();
        assert!(rep.paths_cut >= 4, "{rep:?}");
        let img = render(&out);
        assert_eq!(off_color(&img, area, [255, 255, 255]), 0, "something is still drawn in the area");
        assert_eq!(off_color(&img, area2, [255, 255, 255]), 0);
        // Outside the area everything is as before.
        assert_eq!(pixel(&img, 100.0, 600.0), [204, 230, 255]);
        let red = pixel(&img, 100.0, 400.0);
        assert!(red[0] > 200 && red[1] < 60, "{red:?}");
        let red = pixel(&img, 500.0, 400.0);
        assert!(red[0] > 200 && red[1] < 60, "{red:?}");
        let green = pixel(&img, 275.0, 410.0);
        assert!(green[1] > 100 && green[0] < 60, "{green:?}");
        // The clipped purple square keeps its clip: purple inside it, not outside.
        let purple = pixel(&img, 405.0, 105.0);
        assert!(purple[0] > 100 && purple[1] < 30, "{purple:?}");
        assert_eq!(pixel(&img, 300.0, 50.0), [204, 230, 255]);
        let blue = pixel(&img, 150.0, 315.0);
        assert!(blue[2] > 200 && blue[0] < 60, "{blue:?}");
    }

    #[test]
    fn transparent_and_stencil_images_lose_the_hidden_shape_too() {
        let _g = lock();
        // A black image whose soft mask carries the shape (a "secret" bar
        // inside the area), and a stencil mask with the same idea.
        let n = 40usize;
        let rgb = vec![0u8; n * n * 3];
        let mut alpha = vec![0u8; n * n];
        let mut stencil = vec![0u8; n * n / 8];
        for y in 0..n {
            for x in 0..n {
                if (x < 8) || (16..24).contains(&x) && (10..30).contains(&y) {
                    alpha[y * n + x] = 255;
                    stencil[(y * n + x) / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        // Stencil: 1 bits are painted (with /Decode [1 0]).
        let content = "0 1 0 rg 0 0 612 792 re f q 400 0 0 400 100 300 cm /Im1 Do Q 0 0 1 rg q 400 0 0 400 100 -150 cm /Im2 Do Q";
        let extra = [
            stream(&format!("/Type /XObject /Subtype /Image /Width {n} /Height {n} /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 7 0 R"), &rgb),
            stream(&format!("/Type /XObject /Subtype /Image /Width {n} /Height {n} /ColorSpace /DeviceGray /BitsPerComponent 8"), &alpha),
            stream(&format!("/Type /XObject /Subtype /Image /Width {n} /Height {n} /ImageMask true /Decode [1 0] /BitsPerComponent 1"), &stencil),
        ];
        let bytes = page_pdf(content, "/XObject << /Im1 6 0 R /Im2 8 0 R >>", &extra, "", "");
        // Columns 16..24 of the image: x = 100 + 400 * 16/40 = 260 .. 340.
        let a1 = PdfRect::new(250.0, 320.0, 350.0, 690.0);
        let a2 = PdfRect::new(250.0, 0.0, 350.0, 240.0);
        let before = render(&bytes);
        assert!(off_color(&before, a1, [0, 255, 0]) > 1000);
        let (out, rep) = redact(bytes, "", &[(0, a1), (0, a2)], Some([255, 0, 0])).unwrap();
        assert!(rep.images_changed >= 1, "{rep:?}");
        let img = render(&out);
        assert_eq!(off_color(&img, a1, [255, 0, 0]), 0);
        assert_eq!(off_color(&img, a2, [255, 0, 0]), 0);
        // Transparency kept outside: green shows through, the opaque band is black.
        assert_eq!(pixel(&img, 200.0, 500.0), [0, 255, 0]);
        assert_eq!(pixel(&img, 110.0, 500.0), [0, 0, 0]);
        // The image data itself: no transparent hole shaped like the bar.
        let doc = Document::open(out.clone(), "").unwrap();
        let page = doc.page(0).unwrap();
        for mut o in page.objects().into_iter().filter(|o| o.kind() == ObjKind::Image) {
            let m = o.matrix().unwrap();
            let Some(px) = o.image_pixels_with_alpha(&doc, &page) else { continue };
            let (w, h) = (px.width as usize, px.height as usize);
            for y in 0..h {
                for x in 0..w {
                    let (u, v) = ((x as f32 + 0.5) / w as f32, 1.0 - (y as f32 + 0.5) / h as f32);
                    let (pxx, pyy) = apply(m, u, v);
                    let inside = [a1, a2].iter().any(|r| r.contains_point(pxx, pyy));
                    let p = &px.pixels[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    if inside {
                        assert_eq!(p, &[255, 0, 0, 255], "image pixel {x},{y} keeps old data");
                    }
                }
            }
        }
    }

    #[test]
    fn form_xobject_content_is_removed() {
        let _g = lock();
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 400 100] /Resources << /Font << /F1 5 0 R >> >>",
            b"BT /F1 14 Tf 10 50 Td (FORMSECRET and more words) Tj ET 0 0 1 rg 0 10 380 6 re f",
        );
        let bytes = page_pdf("q 1 0 0 1 100 500 cm /Fm1 Do Q", "/XObject << /Fm1 6 0 R >>", &[form], "", "");
        assert!(raw_has(&bytes, "FORMSECRET"));
        let r = word_rect(&bytes, 0, "FORMSECRET");
        let r = PdfRect::new(r.left - 1.0, 505.0, r.right + 1.0, r.top + 1.0);
        let (out, _rep) = redact(bytes, "", &[(0, r)], None).unwrap();
        assert!(!all_text(&out).contains("FORMSECRET"));
        assert!(!raw_has(&out, "FORMSECRET"), "the form XObject still holds the text");
        assert_eq!(off_color(&render(&out), r, [255, 255, 255]), 0);
    }

    #[test]
    fn annotations_links_and_form_fields_in_the_area_are_gone() {
        let _g = lock();
        let extra = [
            // 6: a filled text field with its appearance.
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (full_name) /V (FIELDSECRET) /Rect [100 600 300 620] /F 4 /P 3 0 R /DA (/Helv 12 Tf 0 g) /AP << /N 7 0 R >> >>".to_string(),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 200 20] /Resources << /Font << /Helv 5 0 R >> >>", b"/Tx BMC BT /Helv 12 Tf 2 5 Td (FIELDSECRET) Tj ET EMC"),
            // 8: another field outside the area, kept.
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (city) /V (Erbil) /Rect [100 300 300 320] /F 4 /P 3 0 R /DA (/Helv 12 Tf 0 g) >>".to_string(),
            // 9, 10: a note inside the area with its pop-up elsewhere; 11: a reply to it outside.
            "<< /Type /Annot /Subtype /Text /Rect [320 600 340 620] /Contents (NOTESECRET) /T (Reviewer) /Popup 10 0 R >>".to_string(),
            "<< /Type /Annot /Subtype /Popup /Rect [400 100 550 200] /Parent 9 0 R >>".to_string(),
            "<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (A reply) /IRT 9 0 R >>".to_string(),
            // 12: a link inside the area.
            "<< /Type /Annot /Subtype /Link /Rect [100 630 300 650] /A << /S /URI /URI (https://example.com/LINKSECRET) >> >>".to_string(),
        ];
        let bytes = page_pdf(
            "BT /F1 12 Tf 100 300 Td (City:) Tj ET",
            "",
            &extra,
            "/Annots [6 0 R 8 0 R 9 0 R 10 0 R 11 0 R 12 0 R]",
            "/AcroForm << /Fields [6 0 R 8 0 R] /DA (/Helv 12 Tf 0 g) >>",
        );
        for s in ["FIELDSECRET", "NOTESECRET", "LINKSECRET"] {
            assert!(raw_has(&bytes, s));
        }
        let area = PdfRect::new(90.0, 590.0, 350.0, 660.0);
        let (out, rep) = redact(bytes, "", &[(0, area)], Some([0, 0, 0])).unwrap();
        assert!(rep.annots_removed >= 3, "{rep:?}");
        for s in ["FIELDSECRET", "NOTESECRET", "LINKSECRET"] {
            assert!(!raw_has(&out, s), "{s} is still in the file");
        }
        assert!(raw_has(&out, "Erbil"), "the field outside the area was lost");
        assert!(raw_has(&out, "A reply"));
        let mut doc = Document::open(out, "").unwrap();
        let fields = crate::pdf::forms::fields(&mut doc);
        assert_eq!(fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["city"]);
        assert!(doc.page(0).unwrap().links().is_empty());
    }

    #[test]
    fn searched_text_is_also_removed_from_metadata_and_bookmarks() {
        let _g = lock();
        let xmp = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>Notes about Alice Johnson</dc:title></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end='w'?>";
        let extra = [
            "<< /Title (Report on ALICE Johnson) /Author (HR) >>".to_string(),
            "<< /Type /Outlines /First 8 0 R /Last 8 0 R /Count 1 >>".to_string(),
            "<< /Title <FEFF0041006C006900630065002000730061006440061007200790020> /Parent 7 0 R /Dest [3 0 R /Fit] >>".to_string(),
            stream("/Type /Metadata /Subtype /XML", xmp.as_bytes()),
            "<< /Type /Annot /Subtype /Text /Rect [500 20 520 40] /Contents (Ask alice about it) >>".to_string(),
        ];
        let objs_pdf = page_pdf(
            "BT /F1 14 Tf 72 700 Td (Name: Alice Johnson, salary 5000) Tj ET",
            "",
            &extra,
            "/Annots [10 0 R]",
            "/Outlines 7 0 R /Metadata 9 0 R",
        );
        // Point the trailer at the information dictionary.
        let s = String::from_utf8_lossy(&objs_pdf).replace("/Root 1 0 R >>", "/Root 1 0 R /Info 6 0 R >>");
        let bytes = s.into_bytes();
        assert!(raw_has(&bytes, "Alice"));
        let opts = search::Options::default();
        let marks: Vec<(usize, PdfRect)> = {
            let doc = Document::open(bytes.clone(), "").unwrap();
            let page = doc.page(0).unwrap();
            let chars = page.text().unwrap().chars();
            let prep = search::prepare(&chars, &opts);
            search::find(&prep, "alice", &opts).into_iter().flat_map(|(a, b)| search::rects(&chars, a, b)).map(|r| (0, r)).collect()
        };
        assert_eq!(marks.len(), 1);
        let (out, rep) = redact_with_terms(bytes, "", &marks, Some([0, 0, 0]), &[("alice".to_string(), opts)]).unwrap();
        assert!(rep.metadata_scrubbed >= 3, "{rep:?}");
        if raw_has(&out, "alice") {
            let raw = String::from_utf8_lossy(&lowlevel::raw_dump(&out)).to_string();
            let i = raw.to_lowercase().find("alice").unwrap_or(0);
            panic!("the name is still in the file: {}", &raw[i.saturating_sub(300)..(i + 100).min(raw.len())]);
        }
        let doc = Document::open(out.clone(), "").unwrap();
        assert_eq!(doc.meta("Title"), "Report on [redacted] Johnson");
        assert_eq!(doc.meta("Author"), "HR");
        let outline = doc.outline(10);
        assert!(outline[0].title.starts_with("[redacted]"), "{:?}", outline[0].title);
        assert!(all_text(&out).contains("salary 5000"));
    }

    #[test]
    fn output_is_one_clean_revision() {
        let _g = lock();
        // Revision 1 has a secret; an incremental update replaced the page
        // content and added a thumbnail. Readers show only revision 2.
        let mut bytes = text_pdf(&[&["OLDSECRET was here"]]);
        let thumb = stream("/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"A");
        let content = "BT /F1 14 Tf 72 740 Td (Public text only) Tj ET";
        let start = bytes.len();
        let mut add = String::new();
        let o5 = start;
        add.push_str(&format!("5 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n", content.len()));
        let o6 = start + add.len();
        add.push_str(&format!("6 0 obj\n{thumb}\nendobj\n"));
        let o4 = start + add.len();
        add.push_str("4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R /Thumb 6 0 R >>\nendobj\n");
        let xref = start + add.len();
        let prev = String::from_utf8_lossy(&bytes).rfind("startxref").map(|i| {
            String::from_utf8_lossy(&bytes)[i + 9..].trim().lines().next().unwrap().trim().parse::<usize>().unwrap()
        });
        add.push_str(&format!(
            "xref\n0 1\n0000000000 65535 f \n4 3\n{o4:010} 00000 n \n{o5:010} 00000 n \n{o6:010} 00000 n \ntrailer\n<< /Size 7 /Root 1 0 R /Prev {} >>\nstartxref\n{xref}\n%%EOF\n",
            prev.unwrap()
        ));
        bytes.extend_from_slice(add.as_bytes());
        assert!(all_text(&bytes).contains("Public text only"));
        assert!(bytes.windows(9).any(|w| w == b"OLDSECRET"));
        let r = word_rect(&bytes, 0, "Public");
        let (out, _) = redact(bytes, "", &[(0, r)], Some([0, 0, 0])).unwrap();
        assert!(!raw_has(&out, "OLDSECRET"), "an earlier revision survived");
        assert!(!out.windows(9).any(|w| w == b"OLDSECRET"));
        assert!(!raw_has(&out, "Public"));
        let text = String::from_utf8_lossy(&out);
        assert_eq!(text.matches("%%EOF").count(), 1);
        assert_eq!(text.matches("startxref").count(), 1);
        assert!(!text.contains("/Prev"));
        assert!(!text.contains("/Thumb"));
    }

    #[test]
    fn opened_forms_look_the_same_outside_the_area() {
        // Scaled, clipped (BBox) and nested form XObjects: after redaction
        // the page is unchanged outside the area.
        let _g = lock();
        let inner = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 40] /Resources << /Font << /F1 5 0 R >> >>",
            b"0.9 0.5 0 rg 0 0 300 40 re f BT /F1 10 Tf 5 15 Td (Nested words here) Tj ET",
        );
        let outer = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 120] /Matrix [1.5 0 0 1.5 0 0] /Resources << /Font << /F1 5 0 R >> /XObject << /In 7 0 R >> >>",
            b"0 0 1 rg 0 10 380 6 re f BT /F1 14 Tf 10 50 Td (Hidden name and visible text) Tj ET q 1 0 0 1 20 70 cm /In Do Q",
        );
        let bytes = page_pdf("0.95 0.95 0.95 rg 0 0 612 792 re f q 0.9 0.1 -0.1 0.9 100 400 cm /Fm1 Do Q", "/XObject << /Fm1 6 0 R >>", &[outer, inner], "", "");
        let r = word_rect(&bytes, 0, "Hidden");
        let r = PdfRect::new(r.left - 1.0, r.bottom - 1.0, r.right + 1.0, r.top + 1.0);
        let before = render(&bytes);
        let (out, _) = redact(bytes, "", &[(0, r)], None).unwrap();
        let text = all_text(&out);
        assert!(!text.contains("Hidden") && text.contains("visible text") && text.contains("Nested words"), "{text}");
        let after = render(&out);
        assert_eq!(off_color(&after, r, [255, 255, 255]), 0);
        // Compare every pixel away from the area (3 px band for anti-aliasing).
        let h = after.height as f32 / SCALE;
        let mut diff = 0;
        for y in 0..after.height {
            for x in 0..after.width {
                let (px, py) = (x as f32 / SCALE, h - y as f32 / SCALE);
                if px > r.left - 1.0 && px < r.right + 1.0 && py > r.bottom - 1.0 && py < r.top + 1.0 {
                    continue;
                }
                let k = ((y * after.width + x) * 4) as usize;
                if (0..3).any(|c| (before.pixels[k + c] as i32 - after.pixels[k + c] as i32).abs() > 40) {
                    diff += 1;
                }
            }
        }
        assert!(diff < 20, "{diff} pixels changed outside the area");
    }

    #[test]
    fn replacement_text_of_marked_content_does_not_survive() {
        let _g = lock();
        let bytes = page_pdf(
            "/Span << /ActualText (ACTUALSECRET) >> BDC BT /F1 14 Tf 72 700 Td (Alice) Tj ET EMC BT /F1 14 Tf 72 650 Td (Other line) Tj ET \
             /Span << /Alt (ALTSECRET) >> BDC BT /F1 14 Tf 72 600 Td (Bob) Tj ( and Carol) Tj ET EMC",
            "",
            &[],
            "",
            "",
        );
        let r1 = word_rect(&bytes, 0, "Bob");
        let doc = Document::open(bytes.clone(), "").unwrap();
        let r0 = doc.page(0).unwrap().objects()[0].bounds().unwrap();
        drop(doc);
        let (out, _) = redact(bytes, "", &[(0, r0), (0, r1)], Some([0, 0, 0])).unwrap();
        let text = all_text(&out);
        assert!(text.contains("Other line") && text.contains("Carol"), "{text}");
        assert!(!text.contains("ACTUALSECRET"), "{text}");
        assert!(!raw_has(&out, "ACTUALSECRET"));
        assert!(!raw_has(&out, "ALTSECRET"));
    }
}
