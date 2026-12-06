//! Making files smaller: pictures are scaled down to the resolution they are
//! shown at and stored again as JPEG, uncompressed streams are deflated,
//! unused objects and thumbnails are dropped, and small objects are packed
//! into compressed object streams.

use super::lowlevel;
use lopdf::content::Content;
use lopdf::{Dictionary, Document as LDoc, Object, ObjectId};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Preset {
    /// Barely visible changes: 200 dpi, quality 85.
    Light,
    /// Good for e-mail: 144 dpi, quality 75.
    Balanced,
    /// Smallest: 96 dpi, quality 60.
    Strong,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub dpi: f32,
    pub quality: u8,
    pub grayscale: bool,
    pub remove_metadata: bool,
}

impl Preset {
    pub fn options(self) -> Options {
        let (dpi, quality) = match self {
            Preset::Light => (200.0, 85),
            Preset::Balanced => (144.0, 75),
            Preset::Strong => (96.0, 60),
        };
        Options { dpi, quality, grayscale: false, remove_metadata: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub bytes: Vec<u8>,
    pub before: u64,
    pub after: u64,
    pub images_total: usize,
    pub images_changed: usize,
}

type M = [f32; 6];

fn mul(a: M, b: M) -> M {
    super::concat(a, b)
}

fn num(o: &Object) -> f32 {
    match o {
        Object::Integer(i) => *i as f32,
        Object::Real(r) => *r,
        _ => 0.0,
    }
}

fn resources_of(doc: &LDoc, page: ObjectId) -> Vec<Dictionary> {
    let mut out = Vec::new();
    if let Ok((own, inherited)) = doc.get_page_resources(page) {
        if let Some(d) = own {
            out.push(d.clone());
        }
        for id in inherited {
            if let Ok(d) = doc.get_dictionary(id) {
                out.push(d.clone());
            }
        }
    }
    out
}

fn xobject(doc: &LDoc, res: &[Dictionary], name: &[u8]) -> Option<ObjectId> {
    for r in res {
        let Ok(xo) = r.get(b"XObject") else { continue };
        let Ok((_, xo)) = doc.dereference(xo) else { continue };
        let Ok(xo) = xo.as_dict() else { continue };
        if let Ok(Object::Reference(id)) = xo.get(name) {
            return Some(*id);
        }
    }
    None
}

/// Records the largest size (points) each image is drawn at.
fn walk_content(doc: &LDoc, content: &[u8], res: &[Dictionary], ctm: M, depth: usize, sizes: &mut HashMap<ObjectId, (f32, f32)>) {
    if depth > 6 {
        return;
    }
    let Ok(ops) = Content::decode(content) else { return };
    let mut stack: Vec<M> = Vec::new();
    let mut cur = ctm;
    for op in ops.operations {
        match op.operator.as_str() {
            "q" => stack.push(cur),
            "Q" => cur = stack.pop().unwrap_or(ctm),
            "cm" if op.operands.len() == 6 => {
                let m: Vec<f32> = op.operands.iter().map(num).collect();
                cur = mul([m[0], m[1], m[2], m[3], m[4], m[5]], cur);
            }
            "Do" => {
                let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else { continue };
                let Some(id) = xobject(doc, res, name) else { continue };
                let Ok(Object::Stream(s)) = doc.get_object(id) else { continue };
                let sub = s.dict.get(b"Subtype").and_then(|o| o.as_name()).unwrap_or(b"");
                if sub == b"Image" {
                    let w = (cur[0] * cur[0] + cur[1] * cur[1]).sqrt();
                    let h = (cur[2] * cur[2] + cur[3] * cur[3]).sqrt();
                    let e = sizes.entry(id).or_insert((0.0, 0.0));
                    e.0 = e.0.max(w);
                    e.1 = e.1.max(h);
                } else if sub == b"Form" {
                    let fm = s
                        .dict
                        .get(b"Matrix")
                        .and_then(|o| o.as_array())
                        .map(|a| a.iter().map(num).collect::<Vec<f32>>())
                        .ok()
                        .filter(|v| v.len() == 6)
                        .map(|v| [v[0], v[1], v[2], v[3], v[4], v[5]])
                        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                    let mut sub_res = Vec::new();
                    if let Ok(r) = s.dict.get(b"Resources") {
                        if let Ok((_, Object::Dictionary(d))) = doc.dereference(r) {
                            sub_res.push(d.clone());
                        }
                    }
                    sub_res.extend_from_slice(res);
                    let data = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                    walk_content(doc, &data, &sub_res, mul(fm, cur), depth + 1, sizes);
                }
            }
            _ => {}
        }
    }
}

fn components(doc: &LDoc, cs: Option<&Object>) -> Option<u8> {
    let cs = cs?;
    let (_, cs) = doc.dereference(cs).ok()?;
    match cs {
        Object::Name(n) if n == b"DeviceRGB" => Some(3),
        Object::Name(n) if n == b"DeviceGray" => Some(1),
        Object::Array(a) if a.first().and_then(|o| o.as_name().ok()) == Some(b"ICCBased") => {
            let s = a.get(1).and_then(|o| doc.dereference(o).ok()).and_then(|(_, o)| o.as_stream().ok())?;
            match s.dict.get(b"N").ok().and_then(|n| n.as_i64().ok()) {
                Some(3) => Some(3),
                Some(1) => Some(1),
                _ => None,
            }
        }
        _ => None,
    }
}

fn encode_jpeg(img: &image::DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    img.write_with_encoder(enc).ok()?;
    Some(out)
}

fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

/// Recompresses one image stream if that makes it clearly smaller.
fn recompress(doc: &mut LDoc, id: ObjectId, shown: (f32, f32), opts: &Options) -> bool {
    let Ok(Object::Stream(s)) = doc.get_object(id) else { return false };
    let d = &s.dict;
    if d.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) || d.has(b"Decode") || d.has(b"Mask") {
        return false;
    }
    let w = d.get(b"Width").and_then(|o| o.as_i64()).unwrap_or(0) as u32;
    let h = d.get(b"Height").and_then(|o| o.as_i64()).unwrap_or(0) as u32;
    let bpc = d.get(b"BitsPerComponent").and_then(|o| o.as_i64()).unwrap_or(8);
    if w < 16 || h < 16 || bpc != 8 {
        return false;
    }
    let filters: Vec<Vec<u8>> = s.filters().map(|f| f.into_iter().map(|x| x.to_vec()).collect()).unwrap_or_default();
    let Some(n) = components(doc, d.get(b"ColorSpace").ok()) else { return false };
    let img: image::DynamicImage = if filters == [b"DCTDecode".to_vec()] {
        match image::load_from_memory_with_format(&s.content, image::ImageFormat::Jpeg) {
            Ok(i) => i,
            Err(_) => return false,
        }
    } else if filters.is_empty() || filters == [b"FlateDecode".to_vec()] {
        let Ok(raw) = s.decompressed_content().or_else(|e| if filters.is_empty() { Ok(s.content.clone()) } else { Err(e) }) else { return false };
        if raw.len() < (w * h * n as u32) as usize {
            return false;
        }
        let raw = raw[..(w * h * n as u32) as usize].to_vec();
        match n {
            3 => image::RgbImage::from_raw(w, h, raw).map(image::DynamicImage::ImageRgb8),
            _ => image::GrayImage::from_raw(w, h, raw).map(image::DynamicImage::ImageLuma8),
        }
        .unwrap_or_else(|| image::DynamicImage::new_luma8(1, 1))
    } else {
        return false;
    };
    if img.width() != w || img.height() != h {
        return false;
    }
    let was_jpeg = !filters.is_empty() && filters[0] == b"DCTDecode";
    let old_len = s.content.len();
    // Target pixels for the size it is shown at.
    let (sw, sh) = (shown.0.max(1.0) / 72.0 * opts.dpi, shown.1.max(1.0) / 72.0 * opts.dpi);
    let k = (sw / w as f32).max(sh / h as f32).min(1.0);
    let mut out = if k < 0.9 {
        let nw = ((w as f32 * k).round() as u32).max(1);
        let nh = ((h as f32 * k).round() as u32).max(1);
        img.resize_exact(nw, nh, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let gray = opts.grayscale || n == 1;
    if gray {
        out = image::DynamicImage::ImageLuma8(out.to_luma8());
    } else {
        out = image::DynamicImage::ImageRgb8(out.to_rgb8());
    }
    let jpeg = encode_jpeg(&out, opts.quality);
    let flate = if was_jpeg { None } else { Some(deflate(out.as_bytes())) };
    // Line art and screenshots stay lossless unless JPEG is far smaller.
    let (data, is_jpeg) = match (jpeg, flate) {
        (Some(j), Some(f)) if j.len() * 2 < f.len() => (j, true),
        (_, Some(f)) => (f, false),
        (Some(j), None) => (j, true),
        (None, None) => return false,
    };
    if data.len() as f32 > old_len as f32 * 0.9 {
        return false;
    }
    let (nw, nh) = (out.width(), out.height());
    let Ok(Object::Stream(s)) = doc.get_object_mut(id) else { return false };
    s.dict.set("Width", Object::Integer(nw as i64));
    s.dict.set("Height", Object::Integer(nh as i64));
    s.dict.set("BitsPerComponent", Object::Integer(8));
    s.dict.set("ColorSpace", Object::Name(if gray { b"DeviceGray".to_vec() } else { b"DeviceRGB".to_vec() }));
    s.dict.set("Filter", Object::Name(if is_jpeg { b"DCTDecode".to_vec() } else { b"FlateDecode".to_vec() }));
    s.dict.remove(b"DecodeParms");
    s.set_content(data);
    true
}

/// Whether compressed bytes open in PDFium with the same number of pages as
/// the input, and every page loads. (The caller holds the PDFium lock.)
fn output_is_sound(input: &[u8], output: &[u8]) -> bool {
    use crate::pdfium::Document;
    let Ok(out) = Document::open(output.to_vec(), "") else { return false };
    let want = match Document::open(input.to_vec(), "") {
        Ok(d) => d.page_count(),
        Err(_) => match lowlevel::load(input) {
            Ok(l) => l.get_pages().len(),
            Err(_) => return false,
        },
    };
    out.page_count() == want && (0..out.page_count()).all(|i| out.page(i).is_ok())
}

/// Compresses a PDF (unencrypted bytes).
pub fn compress(bytes: &[u8], opts: &Options) -> Result<Outcome, String> {
    super::guarded("Compressing", || {
        let mut doc = lowlevel::load(bytes)?;
        let mut sizes: HashMap<ObjectId, (f32, f32)> = HashMap::new();
        for (_, pid) in doc.get_pages() {
            let res = resources_of(&doc, pid);
            let content = doc.get_page_content(pid).unwrap_or_default();
            walk_content(&doc, &content, &res, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut sizes);
        }
        let mut changed = 0;
        let total = sizes.len();
        for (id, shown) in sizes {
            if recompress(&mut doc, id, shown, opts) {
                changed += 1;
            }
        }
        for (_, pid) in doc.get_pages() {
            if let Ok(p) = doc.get_dictionary_mut(pid) {
                p.remove(b"Thumb");
                p.remove(b"PieceInfo");
                if opts.remove_metadata {
                    p.remove(b"Metadata");
                }
            }
        }
        if opts.remove_metadata {
            doc.trailer.remove(b"Info");
            if let Ok(c) = doc.catalog_mut() {
                c.remove(b"Metadata");
                c.remove(b"PieceInfo");
            }
        }
        doc.prune_objects();
        doc.delete_zero_length_streams();
        let out = lowlevel::write_compact(&mut doc)?;
        let before = bytes.len() as u64;
        // Never hand back a file that does not open, or that lost pages: the
        // original is kept instead.
        let out = if output_is_sound(bytes, &out) { out } else { bytes.to_vec() };
        let (bytes_out, after) = if (out.len() as u64) < before {
            let n = out.len() as u64;
            (out, n)
        } else {
            (bytes.to_vec(), before)
        };
        Ok(Outcome { bytes: bytes_out, before, after, images_total: total, images_changed: changed })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::all_text;
    use crate::pdfium::{lock, Document, Rgba};

    /// A page with a large noisy photo shown small, plus text.
    fn photo_pdf() -> Vec<u8> {
        let mut doc = Document::new().unwrap();
        doc.new_page(0, 612.0, 792.0).unwrap();
        let (w, h) = (1600u32, 1200u32);
        let mut seed = 7u32;
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (seed >> 24) as u8 / 4;
                let x = i % w;
                [(x / 7) as u8 ^ n, (i / w / 5) as u8, 128u8.wrapping_add(n), 255]
            })
            .collect();
        let img = Rgba { width: w, height: h, pixels };
        let rgb = image::RgbImage::from_fn(w, h, |x, y| {
            let k = ((y * w + x) * 4) as usize;
            image::Rgb([img.pixels[k], img.pixels[k + 1], img.pixels[k + 2]])
        });
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(rgb)
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95))
            .unwrap();
        {
            let mut obj = doc.new_jpeg_image(&jpg).unwrap();
            obj.set_matrix([200.0, 0.0, 0.0, 150.0, 100.0, 500.0]);
            let mut p = doc.page(0).unwrap();
            p.insert(obj);
            crate::pdf::add_text(&doc, &mut p, "Photo caption", 100.0, 480.0, &Default::default(), true).unwrap();
            p.generate_content().unwrap();
        }
        doc.save(false).unwrap()
    }

    #[test]
    fn photos_shrink_and_text_survives() {
        let _g = lock();
        let input = photo_pdf();
        let out = compress(&input, &Preset::Balanced.options()).unwrap();
        assert_eq!(out.images_total, 1);
        assert_eq!(out.images_changed, 1);
        assert!(out.after * 4 < out.before, "{} -> {}", out.before, out.after);
        let d = Document::open(out.bytes.clone(), "").unwrap();
        let p = d.page(0).unwrap();
        let img = p.objects().into_iter().find(|o| o.kind() == crate::pdfium::ObjKind::Image).unwrap();
        let (w, _) = img.image_pixel_size().unwrap();
        // 200 pt at 144 dpi = 400 px.
        assert!((395..=405).contains(&w), "{w}");
        assert!(all_text(&out.bytes).contains("Photo caption"));
        // Strong is smaller still.
        let s = compress(&input, &Options { grayscale: true, ..Preset::Strong.options() }).unwrap();
        assert!(s.after < out.after);
    }

    #[test]
    fn text_only_file_never_grows() {
        let _g = lock();
        let input = crate::pdf::testutil::text_pdf(&[&["Small"]]);
        let out = compress(&input, &Preset::Strong.options()).unwrap();
        assert!(out.after <= out.before);
        assert!(all_text(&out.bytes).contains("Small"));
    }

    #[test]
    fn broken_output_is_never_returned() {
        let _g = lock();
        let three = crate::pdf::testutil::text_pdf(&[&["A"], &["B"], &["C"]]);
        let two = crate::pdf::testutil::text_pdf(&[&["A"], &["B"]]);
        assert!(output_is_sound(&three, &three));
        assert!(!output_is_sound(&three, &two), "a page went missing");
        assert!(!output_is_sound(&three, &three[..40]), "does not open");
        assert!(!output_is_sound(&three, b""));
    }

    /// Damaged files that PDFium repairs but lopdf reads differently must
    /// never come out of compression with pages missing.
    #[test]
    fn damaged_input_never_loses_pages() {
        let _g = lock();
        let lines: Vec<String> = (0..40).map(|i| format!("Line {i} of padding text to make streams compressible")).collect();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let good = crate::pdf::testutil::text_pdf(&[&refs, &refs, &refs]);
        let text = String::from_utf8_lossy(&good).to_string();
        let mut variants: Vec<Vec<u8>> = Vec::new();
        // 1. A page object's cross-reference entry points at the wrong place.
        let xref = text.find("xref\n").unwrap();
        let entries: Vec<usize> = text[xref..].match_indices(" 00000 n").map(|(i, _)| xref + i - 10).collect();
        for k in 3..entries.len() {
            let mut v = good.clone();
            v[entries[k]..entries[k] + 10].copy_from_slice(b"0000000009");
            variants.push(v);
        }
        // 2. Truncated in the middle of the body, and the xref table gone.
        variants.push(good[..xref].to_vec());
        // 3. The page tree's Count is wrong.
        variants.push(text.replace("/Count 3", "/Count 2").into_bytes());
        let opts = Preset::Strong.options();
        for (i, v) in variants.iter().enumerate() {
            let Ok(want) = Document::open(v.clone(), "").map(|d| d.page_count()) else { continue };
            if let Ok(out) = compress(v, &opts) {
                let d = Document::open(out.bytes.clone(), "").unwrap_or_else(|e| panic!("variant {i}: output does not open: {e}"));
                assert_eq!(d.page_count(), want, "variant {i}: pages lost");
            }
        }
    }
}
