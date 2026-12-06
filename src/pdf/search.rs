//! Text search that works for Kurdish and Arabic as well as Latin text.
//!
//! Text in PDFs often stores Arabic letters as "presentation forms" (one
//! code per joined shape), mixes Arabic and Persian/Kurdish code points for
//! the same letter (ي/ی, ك/ک), carries tatweel and vowel marks, or uses
//! Eastern Arabic digits. Both the page text and the query are folded to one
//! form before matching, and an index maps every match back to characters on
//! the page so it can be highlighted. Files that store right-to-left words in
//! visual (reversed) order are found too.

use crate::pdfium::{PdfRect, TextChar};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Options {
    pub match_case: bool,
    pub whole_word: bool,
    /// Treat letter variants, vowel marks and digits loosely (on by default).
    pub strict_letters: bool,
}

fn fold_char(c: char, opts: &Options, out: &mut String) {
    // NFKC turns presentation forms into the base letters and compatibility
    // characters (ligatures, full-width forms) into plain ones.
    for c in std::iter::once(c).nfkc() {
        let mapped: Option<char> = if opts.strict_letters {
            Some(c)
        } else {
            match c {
                // Tatweel and Arabic vowel marks: dropped.
                '\u{0640}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => None,
                // Yeh variants.
                '\u{064A}' | '\u{0649}' | '\u{06CC}' => Some('\u{06CC}'),
                // Kaf variants.
                '\u{0643}' => Some('\u{06A9}'),
                // Heh / ae / teh marbuta (often typed interchangeably).
                '\u{0647}' | '\u{06D5}' | '\u{0629}' | '\u{06C1}' => Some('\u{06D5}'),
                // Alef with marks.
                '\u{0623}' | '\u{0625}' | '\u{0622}' | '\u{0671}' => Some('\u{0627}'),
                // Arabic-Indic and Extended Arabic-Indic digits.
                '\u{0660}'..='\u{0669}' => char::from_u32('0' as u32 + (c as u32 - 0x0660)),
                '\u{06F0}'..='\u{06F9}' => char::from_u32('0' as u32 + (c as u32 - 0x06F0)),
                // Zero-width joiners and marks.
                '\u{200B}'..='\u{200F}' | '\u{FEFF}' | '\u{00AD}' => None,
                // Typographic quotes and dashes.
                '\u{2018}' | '\u{2019}' => Some('\''),
                '\u{201C}' | '\u{201D}' => Some('"'),
                '\u{2010}'..='\u{2015}' => Some('-'),
                _ => Some(c),
            }
        };
        if let Some(m) = mapped {
            if opts.match_case {
                out.push(m);
            } else {
                out.extend(m.to_lowercase());
            }
        }
    }
}

/// Folds a query or text to the comparison form; whitespace becomes one space.
pub fn fold(s: &str, opts: &Options) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
            }
            space = true;
            continue;
        }
        space = false;
        fold_char(c, opts, &mut out);
    }
    out.trim_end().to_string()
}

/// Page text prepared for searching.
pub struct Prepared {
    folded: Vec<char>,
    /// For each folded char, the index of the page character it came from.
    origin: Vec<usize>,
}

pub fn prepare(chars: &[TextChar], opts: &Options) -> Prepared {
    let mut folded = Vec::with_capacity(chars.len());
    let mut origin = Vec::with_capacity(chars.len());
    let mut space = false;
    let mut buf = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.ch.is_whitespace() || c.ch == '\u{FFFE}' || c.ch == '\u{2}' {
            if !space && !folded.is_empty() {
                folded.push(' ');
                origin.push(i);
            }
            space = true;
            continue;
        }
        space = false;
        buf.clear();
        fold_char(c.ch, opts, &mut buf);
        for f in buf.chars() {
            folded.push(f);
            origin.push(i);
        }
    }
    Prepared { folded, origin }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Character ranges (first, last inclusive) of every match on a page.
pub fn find(p: &Prepared, query: &str, opts: &Options) -> Vec<(usize, usize)> {
    let q: Vec<char> = fold(query, opts).chars().collect();
    if q.is_empty() || q.len() > p.folded.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut tries = vec![q.clone()];
    // Right-to-left words stored in visual order read backwards.
    if q.iter().any(|c| matches!(*c as u32, 0x0590..=0x08FF)) {
        let rev: Vec<char> = q.iter().rev().copied().collect();
        if rev != q {
            tries.push(rev);
        }
    }
    for pat in tries {
        let n = pat.len();
        let mut i = 0;
        while i + n <= p.folded.len() {
            if p.folded[i..i + n] == pat[..] {
                let ok = !opts.whole_word
                    || ((i == 0 || !is_word(p.folded[i - 1])) && (i + n == p.folded.len() || !is_word(p.folded[i + n])));
                if ok {
                    out.push((p.origin[i], p.origin[i + n - 1]));
                    i += n;
                    continue;
                }
            }
            i += 1;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Replaces every match of `query` in a plain string (matched the same way
/// as on pages) with `with`. `None` when there is no match.
pub fn replace_matches(text: &str, query: &str, opts: &Options, with: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut folded = Vec::with_capacity(chars.len());
    let mut origin = Vec::with_capacity(chars.len());
    let mut space = false;
    let mut buf = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_whitespace() {
            if !space && !folded.is_empty() {
                folded.push(' ');
                origin.push(i);
            }
            space = true;
            continue;
        }
        space = false;
        buf.clear();
        fold_char(c, opts, &mut buf);
        for f in buf.chars() {
            folded.push(f);
            origin.push(i);
        }
    }
    let hits = find(&Prepared { folded, origin }, query, opts);
    if hits.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut next = 0;
    for (a, b) in hits {
        if a < next {
            continue;
        }
        out.extend(&chars[next..a]);
        out.push_str(with);
        next = b + 1;
    }
    out.extend(&chars[next.min(chars.len())..]);
    Some(out)
}

/// Rectangles covering characters first..=last, one per line.
pub fn rects(chars: &[TextChar], first: usize, last: usize) -> Vec<PdfRect> {
    let mut out: Vec<PdfRect> = Vec::new();
    for c in chars.iter().take(last + 1).skip(first) {
        let b = if c.loose.width() > 0.01 { c.loose } else { c.rect };
        if b.width() <= 0.01 || b.height() <= 0.01 {
            continue;
        }
        match out.last_mut() {
            // Same line: vertical overlap of more than half.
            Some(r) if {
                let ov = r.top.min(b.top) - r.bottom.max(b.bottom);
                ov > 0.5 * b.height().min(r.height())
            } =>
            {
                *r = r.union(&b)
            }
            _ => out.push(b),
        }
    }
    out
}

/// The text of characters first..=last, for copying.
pub fn text_of(chars: &[TextChar], first: usize, last: usize) -> String {
    let mut s = String::new();
    for c in chars.iter().take(last + 1).skip(first) {
        match c.ch {
            '\r' => {}
            '\u{2}' | '\u{FFFE}' => {}
            ch => s.push(ch),
        }
    }
    s.replace("\n", "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<TextChar> {
        s.chars()
            .enumerate()
            .map(|(i, ch)| TextChar {
                ch,
                rect: PdfRect::new(i as f32 * 10.0, 0.0, i as f32 * 10.0 + 8.0, 10.0),
                loose: PdfRect::new(i as f32 * 10.0, 0.0, i as f32 * 10.0 + 10.0, 12.0),
                size: 10.0,
            })
            .collect()
    }

    #[test]
    fn latin_case_and_words() {
        let c = chars("The Cat scattered cats");
        let o = Options::default();
        let p = prepare(&c, &o);
        assert_eq!(find(&p, "cat", &o).len(), 3);
        let w = Options { whole_word: true, ..o };
        assert_eq!(find(&prepare(&c, &w), "cat", &w), vec![(4, 6)]);
        let mc = Options { match_case: true, ..o };
        assert_eq!(find(&prepare(&c, &mc), "Cat", &mc).len(), 1);
    }

    #[test]
    fn arabic_and_kurdish_variants() {
        let o = Options::default();
        // Presentation forms (as many PDFs store them) match base letters.
        let pf = chars("\u{FEB3}\u{FEE0}\u{FE8E}\u{FEED}"); // سلاو in presentation forms
        assert_eq!(find(&prepare(&pf, &o), "سلاو", &o).len(), 1);
        // Arabic yeh/kaf vs Kurdish yeh/keheh, tatweel, Eastern digits.
        let t = chars("كتيب ـ ١٢٣");
        assert_eq!(find(&prepare(&t, &o), "کتێب", &o).len(), 0, "ێ is a different letter");
        assert_eq!(find(&prepare(&t, &o), "کتیب", &o).len(), 1);
        assert_eq!(find(&prepare(&t, &o), "123", &o).len(), 1);
        // Visual-order storage (reversed) is found too.
        let rev: String = "سڵاو".chars().rev().collect();
        assert_eq!(find(&prepare(&chars(&rev), &o), "سڵاو", &o).len(), 1);
        // Kurdish ە and Arabic ه / ة fold together.
        assert_eq!(find(&prepare(&chars("مەدرەسە"), &o), "مدرسة", &o).len(), 0);
        assert_eq!(find(&prepare(&chars("خانە"), &o), "خانه", &o).len(), 1);
    }

    #[test]
    fn rects_join_per_line() {
        let c = chars("hello world");
        let r = rects(&c, 0, 4);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].left, 0.0);
        assert_eq!(text_of(&c, 6, 10), "world");
    }
}
