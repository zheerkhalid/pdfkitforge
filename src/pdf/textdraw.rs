//! Text that PDFKitForge adds to pages (text boxes, stamps, watermarks,
//! headers, page numbers, typed signatures), laid out properly for every
//! script.
//!
//! The 14 standard PDF fonts only cover Western European letters, and PDF
//! viewers do not shape text, so Kurdish or Arabic written with them would
//! come out backwards and with unjoined letters. Instead the text is ordered
//! with the Unicode bidirectional algorithm, shaped with HarfBuzz (rustybuzz)
//! using the Windows fonts, and drawn as vector outlines. The words stay sharp
//! at any zoom and print exactly as shown; where search matters an invisible
//! text layer is added on top (see `stamp::add_text`).

use rustybuzz::ttf_parser;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use unicode_bidi::BidiInfo;

/// One step of an outline, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    M(f32, f32),
    L(f32, f32),
    C(f32, f32, f32, f32, f32, f32),
    Z,
}

/// Laid-out text: outlines with the origin at the top-left corner of the
/// block, x to the right and y up (so lines go down into negative y).
#[derive(Clone, Debug, Default)]
pub struct Outline {
    pub segs: Vec<Seg>,
    pub width: f32,
    pub height: f32,
    /// Lines that had characters no installed font could draw.
    pub missing: usize,
    /// Per line: baseline y, left x and width (for invisible search text).
    pub lines: Vec<LineBox>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineBox {
    pub text: String,
    pub baseline: f32,
    pub x: f32,
    pub width: f32,
    /// Left-to-right lines only: each word with the spaces after it, and
    /// the x where its letters start and end within the line, so search
    /// boxes match the drawn letters.
    pub words: Vec<(String, f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Align {
    /// Left for left-to-right text, right for right-to-left text.
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum Style {
    #[default]
    Regular,
    Bold,
    /// Handwriting-like, for typed signatures.
    Script,
    /// A second handwriting font.
    Script2,
}

struct FontFile {
    path: PathBuf,
    data: OnceLock<Option<Arc<Vec<u8>>>>,
}

impl FontFile {
    fn bytes(&self) -> Option<Arc<Vec<u8>>> {
        self.data
            .get_or_init(|| std::fs::read(&self.path).ok().map(Arc::new))
            .clone()
    }
}

fn fonts_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts")
}

fn chain(style: Style) -> &'static [FontFile] {
    static SETS: OnceLock<Vec<Vec<FontFile>>> = OnceLock::new();
    let sets = SETS.get_or_init(|| {
        let dir = fonts_dir();
        let make = |names: &[&str]| -> Vec<FontFile> {
            names
                .iter()
                .map(|n| FontFile {
                    path: dir.join(n),
                    data: OnceLock::new(),
                })
                .filter(|f| f.path.is_file())
                .collect()
        };
        // Fallbacks after the first font: Kurdish and Arabic (Segoe UI and
        // Tahoma have every Sorani letter), symbols, then East Asian fonts.
        let tail = [
            "segoeui.ttf",
            "tahoma.ttf",
            "arial.ttf",
            "seguisym.ttf",
            "Nirmala.ttc",
            "msyh.ttc",
            "malgun.ttf",
            "YuGothR.ttc",
        ];
        let regular: Vec<&str> = tail.to_vec();
        let mut bold = vec!["segoeuib.ttf", "tahomabd.ttf", "arialbd.ttf"];
        bold.extend_from_slice(&tail);
        let mut script = vec!["segoesc.ttf", "Inkfree.ttf"];
        script.extend_from_slice(&tail);
        let mut script2 = vec!["Inkfree.ttf", "segoesc.ttf"];
        script2.extend_from_slice(&tail);
        vec![make(&regular), make(&bold), make(&script), make(&script2)]
    });
    match style {
        Style::Regular => &sets[0],
        Style::Bold => &sets[1],
        Style::Script => &sets[2],
        Style::Script2 => &sets[3],
    }
}

/// The font files that would be used for `style`, for embedding the
/// invisible search text: the first one that covers every character.
pub fn font_for(text: &str, style: Style) -> Option<Arc<Vec<u8>>> {
    let fonts = chain(style);
    let mut first = None;
    for f in fonts {
        let Some(bytes) = f.bytes() else { continue };
        if first.is_none() {
            first = Some(bytes.clone());
        }
        if let Ok(face) = ttf_parser::Face::parse(&bytes, 0) {
            if text.chars().filter(|c| !c.is_whitespace()).all(|c| face.glyph_index(c).is_some()) {
                return Some(bytes);
            }
        }
    }
    first
}

/// Whether the system has a font for this style (handwriting fonts may be
/// missing on stripped-down Windows editions).
pub fn has_style(style: Style) -> bool {
    let fonts = chain(style);
    match style {
        Style::Script => fonts.first().map(|f| f.path.ends_with("segoesc.ttf")).unwrap_or(false),
        Style::Script2 => fonts.first().map(|f| f.path.ends_with("Inkfree.ttf")).unwrap_or(false),
        _ => !fonts.is_empty(),
    }
}

struct Pen<'a> {
    out: &'a mut Vec<Seg>,
    scale: f32,
    dx: f32,
    dy: f32,
    last: (f32, f32),
}

impl ttf_parser::OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = (self.dx + x * self.scale, self.dy + y * self.scale);
        self.out.push(Seg::M(p.0, p.1));
        self.last = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = (self.dx + x * self.scale, self.dy + y * self.scale);
        self.out.push(Seg::L(p.0, p.1));
        self.last = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let q = (self.dx + x1 * self.scale, self.dy + y1 * self.scale);
        let p = (self.dx + x * self.scale, self.dy + y * self.scale);
        let (x0, y0) = self.last;
        // Quadratic to cubic.
        let c1 = (x0 + 2.0 / 3.0 * (q.0 - x0), y0 + 2.0 / 3.0 * (q.1 - y0));
        let c2 = (p.0 + 2.0 / 3.0 * (q.0 - p.0), p.1 + 2.0 / 3.0 * (q.1 - p.1));
        self.out.push(Seg::C(c1.0, c1.1, c2.0, c2.1, p.0, p.1));
        self.last = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let s = self.scale;
        let p = (self.dx + x * s, self.dy + y * s);
        self.out.push(Seg::C(
            self.dx + x1 * s,
            self.dy + y1 * s,
            self.dx + x2 * s,
            self.dy + y2 * s,
            p.0,
            p.1,
        ));
        self.last = p;
    }
    fn close(&mut self) {
        self.out.push(Seg::Z);
    }
}

/// A run of text in one font and direction, ready to shape.
struct Run {
    text: String,
    font: usize,
    rtl: bool,
    /// Byte offset of the run in its line.
    start: usize,
}

fn pick_font(faces: &[Option<rustybuzz::Face<'_>>], c: char) -> Option<usize> {
    faces
        .iter()
        .position(|f| f.as_ref().map(|f| f.glyph_index(c).is_some()).unwrap_or(false))
}

/// Lays out `text` (lines separated by '\n') at `size` points.
pub fn layout(text: &str, size: f32, style: Style, align: Align) -> Outline {
    let files = chain(style);
    let datas: Vec<Option<Arc<Vec<u8>>>> = files.iter().map(|f| f.bytes()).collect();
    let faces: Vec<Option<rustybuzz::Face<'_>>> = datas
        .iter()
        .map(|d| d.as_ref().and_then(|d| rustybuzz::Face::from_slice(d, 0)))
        .collect();
    let mut out = Outline::default();
    let Some(primary) = faces.iter().flatten().next() else {
        out.missing = text.lines().count();
        return out;
    };
    let upem = primary.units_per_em() as f32;
    let scale = size / upem;
    let asc = primary.ascender() as f32 * scale;
    let desc = primary.descender() as f32 * scale;
    let gap = primary.line_gap() as f32 * scale;
    let line_h = (asc - desc + gap).max(size * 1.1);

    struct LaidLine {
        segs: Vec<Seg>,
        width: f32,
        rtl: bool,
        text: String,
        words: Vec<(String, f32, f32)>,
    }
    let mut laid = Vec::new();
    for (li, line) in text.split('\n').enumerate() {
        let line = line.trim_end_matches('\r');
        let baseline = -asc - li as f32 * line_h;
        let mut segs = Vec::new();
        let mut x = 0.0f32;
        let mut rtl_para = false;
        let mut any_rtl = false;
        // x where each character (by byte offset) starts.
        let mut char_x: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
        if !line.is_empty() {
            let bidi = BidiInfo::new(line, None);
            for para in &bidi.paragraphs {
                rtl_para = para.level.is_rtl();
                let (levels, runs) = bidi.visual_runs(para, para.range.clone());
                for range in runs {
                    let rtl = levels[range.start].is_rtl();
                    any_rtl |= rtl;
                    // Split the directional run by font, in logical order.
                    let mut pieces: Vec<Run> = Vec::new();
                    let mut prev_font = None;
                    for (ci, c) in line[range.clone()].char_indices() {
                        let font = if c.is_whitespace() || c.is_control() {
                            prev_font.or_else(|| pick_font(&faces, c))
                        } else {
                            pick_font(&faces, c)
                        };
                        let font = match font {
                            Some(f) => f,
                            None => {
                                out.missing += 1;
                                faces.iter().position(|f| f.is_some()).unwrap_or(0)
                            }
                        };
                        match pieces.last_mut() {
                            Some(p) if p.font == font => p.text.push(c),
                            _ => pieces.push(Run { text: c.to_string(), font, rtl, start: range.start + ci }),
                        }
                        prev_font = Some(font);
                    }
                    if rtl {
                        pieces.reverse();
                    }
                    for p in pieces {
                        let Some(face) = faces[p.font].as_ref() else { continue };
                        let fscale = size / face.units_per_em() as f32;
                        let mut buf = rustybuzz::UnicodeBuffer::new();
                        buf.push_str(&p.text);
                        buf.set_direction(if p.rtl {
                            rustybuzz::Direction::RightToLeft
                        } else {
                            rustybuzz::Direction::LeftToRight
                        });
                        buf.guess_segment_properties();
                        let shaped = rustybuzz::shape(face, &[], buf);
                        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                            char_x.entry(p.start + info.cluster as usize).or_insert(x);
                            let gx = x + pos.x_offset as f32 * fscale;
                            let gy = baseline + pos.y_offset as f32 * fscale;
                            let mut pen = Pen { out: &mut segs, scale: fscale, dx: gx, dy: gy, last: (gx, gy) };
                            face.outline_glyph(ttf_parser::GlyphId(info.glyph_id as u16), &mut pen);
                            x += pos.x_advance as f32 * fscale;
                        }
                    }
                }
            }
        }
        let mut words = Vec::new();
        if !any_rtl && !rtl_para {
            // Words with their trailing spaces, in reading order.
            let mut starts = Vec::new();
            let mut prev_space = true;
            for (bi, c) in line.char_indices() {
                if !c.is_whitespace() && prev_space {
                    starts.push(bi);
                }
                prev_space = c.is_whitespace();
            }
            let x_at = |b: usize| -> f32 {
                // The nearest character start at or before b (ligatures).
                (0..=b).rev().find_map(|k| char_x.get(&k).copied()).unwrap_or(0.0)
            };
            for (k, &st) in starts.iter().enumerate() {
                let end = starts.get(k + 1).copied().unwrap_or(line.len());
                let w = &line[st..end];
                let letters_end = st + w.trim_end().len();
                let x1 = if letters_end < line.len() { x_at(letters_end) } else { x };
                words.push((w.to_string(), x_at(st), x1));
            }
        }
        laid.push(LaidLine { segs, width: x, rtl: rtl_para, text: line.to_string(), words });
    }
    let width = laid.iter().map(|l| l.width).fold(0.0, f32::max);
    for (li, l) in laid.into_iter().enumerate() {
        let a = match align {
            Align::Auto if l.rtl => Align::Right,
            Align::Auto => Align::Left,
            a => a,
        };
        let shift = match a {
            Align::Center => (width - l.width) / 2.0,
            Align::Right => width - l.width,
            _ => 0.0,
        };
        let baseline = -asc - li as f32 * line_h;
        out.lines.push(LineBox { text: l.text, baseline, x: shift, width: l.width, words: l.words });
        for s in l.segs {
            out.segs.push(match s {
                Seg::M(x, y) => Seg::M(x + shift, y),
                Seg::L(x, y) => Seg::L(x + shift, y),
                Seg::C(a, b, c, d, e, f) => Seg::C(a + shift, b, c + shift, d, e + shift, f),
                Seg::Z => Seg::Z,
            });
        }
    }
    out.width = width;
    let n = text.split('\n').count().max(1) as f32;
    out.height = asc - desc + (n - 1.0) * line_h;
    out
}

/// The outline as PDF path operators, transformed by `m` (a b c d e f),
/// filled with the non-zero rule. For annotation appearance streams.
pub fn to_content(segs: &[Seg], m: [f32; 6]) -> String {
    let t = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    let mut s = String::with_capacity(segs.len() * 24);
    use std::fmt::Write;
    for seg in segs {
        match *seg {
            Seg::M(x, y) => {
                let (x, y) = t(x, y);
                let _ = write!(s, "{x:.2} {y:.2} m\n");
            }
            Seg::L(x, y) => {
                let (x, y) = t(x, y);
                let _ = write!(s, "{x:.2} {y:.2} l\n");
            }
            Seg::C(a, b, c, d, e, f) => {
                let (a, b) = t(a, b);
                let (c, d) = t(c, d);
                let (e, f) = t(e, f);
                let _ = write!(s, "{a:.2} {b:.2} {c:.2} {d:.2} {e:.2} {f:.2} c\n");
            }
            Seg::Z => s.push_str("h\n"),
        }
    }
    if !s.is_empty() {
        s.push_str("f\n");
    }
    s
}

/// The characters of one line in display (left to right) order, the way
/// PDF producers store right-to-left text and the way PDF text extractors
/// expect it. (Extractors may still mix up a right-to-left line with
/// separate left-to-right text on the same baseline.)
pub fn visual_order(line: &str) -> String {
    let bidi = BidiInfo::new(line, None);
    let mut out = String::with_capacity(line.len());
    for para in &bidi.paragraphs {
        out.push_str(&bidi.reorder_line(para, para.range.clone()));
    }
    out
}

/// Whether every character can be written with the standard fonts
/// (WinAnsi encoding), so the text can be real, selectable PDF text.
pub fn is_win_ansi(text: &str) -> bool {
    text.chars().all(|c| {
        let u = c as u32;
        (0x20..=0x7e).contains(&u)
            || (0xa0..=0xff).contains(&u)
            || matches!(c, '€' | '‚' | 'ƒ' | '„' | '…' | '†' | '‡' | 'ˆ' | '‰' | 'Š' | '‹' | 'Œ' | 'Ž' | '‘' | '’' | '“' | '”' | '•' | '–' | '—' | '˜' | '™' | 'š' | '›' | 'œ' | 'ž' | 'Ÿ' | '\n')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_kurdish_and_mixed_text_lay_out() {
        let latin = layout("Hello", 20.0, Style::Regular, Align::Auto);
        assert!(latin.width > 30.0 && latin.width < 80.0, "{}", latin.width);
        assert_eq!(latin.missing, 0);
        assert!(latin.segs.len() > 20);

        // Sorani Kurdish with letters that have no presentation forms.
        let ku = layout("سڵاو ڕۆژ باش ێ", 20.0, Style::Regular, Align::Auto);
        assert_eq!(ku.missing, 0, "a Kurdish letter has no font");
        assert!(ku.width > 40.0);

        // Mixed lines: two lines, the block is as wide as the widest.
        let mixed = layout("Invoice ٢٠٢٦\nپسوولە 15", 12.0, Style::Bold, Align::Center);
        assert_eq!(mixed.lines.len(), 2);
        assert!(mixed.height > 24.0);
    }

    #[test]
    fn arabic_letters_are_joined() {
        // Joined (shaped) Arabic is narrower than the same letters drawn
        // in their isolated forms one by one.
        let joined = layout("بببب", 20.0, Style::Regular, Align::Auto).width;
        let isolated = layout("ب ب ب ب", 20.0, Style::Regular, Align::Auto).width
            - 3.0 * layout(" ", 20.0, Style::Regular, Align::Auto).width;
        assert!(joined < isolated * 0.9, "joined {joined} isolated {isolated}");
    }

    #[test]
    fn win_ansi_detection() {
        assert!(is_win_ansi("Page 3 of 10 – Café"));
        assert!(!is_win_ansi("لاپەڕە ٣"));
        assert!(!is_win_ansi("Ελλάδα"));
    }

    #[test]
    fn content_stream_is_filled_path() {
        let o = layout("A", 10.0, Style::Regular, Align::Left);
        let c = to_content(&o.segs, [1.0, 0.0, 0.0, 1.0, 100.0, 200.0]);
        assert!(c.contains(" m\n") && c.ends_with("f\n"));
    }
}
