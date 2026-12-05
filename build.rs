//! Build script: renders the PDFKitForge icon (vector, via tiny-skia) into a
//! multi-size .ico and a PNG for the window, packs the PDFium library into
//! the program, then embeds the icon, manifest and version info.

#![allow(clippy::field_reassign_with_default)]

use std::io::Write;
use std::{env, fs, path::PathBuf};
use tiny_skia::*;

fn rounded_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Path {
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.quad_to(x1, y0, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.quad_to(x0, y1, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.quad_to(x0, y0, x0 + r, y0);
    pb.close();
    pb.finish().expect("rounded rect")
}

/// The gradient of the background: ruby red to deep navy.
fn gradient(s: f32) -> Shader<'static> {
    LinearGradient::new(
        Point::from_xy(8.0 * s, 8.0 * s),
        Point::from_xy(248.0 * s, 248.0 * s),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(0xe6, 0x39, 0x46, 255)),
            GradientStop::new(1.0, Color::from_rgba8(0x1d, 0x35, 0x57, 255)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .expect("gradient")
}

/// A page with a folded top-right corner.
fn page_path(s: f32, x0: f32, y0: f32, x1: f32, y1: f32, fold: f32) -> Path {
    let mut pb = PathBuilder::new();
    pb.move_to((x0 + 12.0) * s, y0 * s);
    pb.line_to((x1 - fold) * s, y0 * s);
    pb.line_to(x1 * s, (y0 + fold) * s);
    pb.line_to(x1 * s, (y1 - 12.0) * s);
    pb.quad_to(x1 * s, y1 * s, (x1 - 12.0) * s, y1 * s);
    pb.line_to((x0 + 12.0) * s, y1 * s);
    pb.quad_to(x0 * s, y1 * s, x0 * s, (y1 - 12.0) * s);
    pb.line_to(x0 * s, (y0 + 12.0) * s);
    pb.quad_to(x0 * s, y0 * s, (x0 + 12.0) * s, y0 * s);
    pb.close();
    pb.finish().expect("page")
}

fn render_icon(size: u32) -> Vec<u8> {
    let mut pm = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32 / 256.0;
    let id = Transform::identity();

    let bg = rounded_rect(8.0 * s, 8.0 * s, 248.0 * s, 248.0 * s, 56.0 * s);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.shader = gradient(s);
    pm.fill_path(&bg, &paint, FillRule::Winding, id, None);

    let mut white = Paint::default();
    white.anti_alias = true;
    white.set_color_rgba8(255, 255, 255, 255);
    let mut ghost = Paint::default();
    ghost.anti_alias = true;
    ghost.set_color_rgba8(255, 255, 255, 110);
    let mut ink = Paint::default();
    ink.anti_alias = true;
    ink.set_color_rgba8(0x1d, 0x35, 0x57, 255);
    let mut red = Paint::default();
    red.anti_alias = true;
    red.set_color_rgba8(0xe6, 0x39, 0x46, 255);
    let round = |width: f32| Stroke {
        width: width * s,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    let small = size < 32;
    if small {
        // At 16-24 px: one page with a bold red band.
        let page = page_path(s, 58.0, 34.0, 198.0, 222.0, 46.0);
        pm.fill_path(&page, &white, FillRule::Winding, id, None);
        let band = rounded_rect(82.0 * s, 120.0 * s, 174.0 * s, 166.0 * s, 10.0 * s);
        pm.fill_path(&band, &red, FillRule::Winding, id, None);
        return pm.encode_png().expect("png");
    }

    // A second page behind: a stack of documents.
    let back = page_path(s, 70.0, 30.0, 196.0, 196.0, 30.0);
    pm.fill_path(&back, &ghost, FillRule::Winding, id, None);
    // The front page.
    let page = page_path(s, 46.0, 56.0, 172.0, 226.0, 34.0);
    pm.fill_path(&page, &white, FillRule::Winding, id, None);
    // The folded corner.
    let mut pb = PathBuilder::new();
    pb.move_to(138.0 * s, 56.0 * s);
    pb.line_to(138.0 * s, 82.0 * s);
    pb.quad_to(138.0 * s, 90.0 * s, 146.0 * s, 90.0 * s);
    pb.line_to(172.0 * s, 90.0 * s);
    pb.close();
    let corner = pb.finish().expect("corner");
    let mut fold = Paint::default();
    fold.anti_alias = true;
    fold.set_color_rgba8(0xd5, 0xdc, 0xe8, 255);
    pm.fill_path(&corner, &fold, FillRule::Winding, id, None);
    // A red heading and three lines of text.
    let mut pb = PathBuilder::new();
    pb.move_to(68.0 * s, 96.0 * s);
    pb.line_to(116.0 * s, 96.0 * s);
    let heading = pb.finish().expect("heading");
    pm.stroke_path(&heading, &red, &round(14.0), id, None);
    for (y, x1) in [(130.0, 150.0), (156.0, 150.0), (182.0, 112.0)] {
        let mut pb = PathBuilder::new();
        pb.move_to(68.0 * s, y * s);
        pb.line_to(x1 * s, y * s);
        let line = pb.finish().expect("line");
        pm.stroke_path(&line, &ink, &round(10.0), id, None);
    }

    // The kit: a round badge with a pen nib, cut out of the page with a ring.
    let (cx, cy, r) = (176.0, 184.0, 44.0);
    let mut pb = PathBuilder::new();
    pb.push_circle(cx * s, cy * s, (r + 9.0) * s);
    let ring = pb.finish().expect("ring");
    pm.fill_path(&ring, &paint, FillRule::Winding, id, None);
    let mut pb = PathBuilder::new();
    pb.push_circle(cx * s, cy * s, r * s);
    let badge = pb.finish().expect("badge");
    pm.fill_path(&badge, &red, FillRule::Winding, id, None);
    // Pen nib pointing down-left.
    let t = Transform::from_rotate(45.0).post_translate(cx * s, cy * s);
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, 28.0 * s);
    pb.line_to(-14.0 * s, 2.0 * s);
    pb.line_to(-10.0 * s, -18.0 * s);
    pb.line_to(10.0 * s, -18.0 * s);
    pb.line_to(14.0 * s, 2.0 * s);
    pb.close();
    let nib = pb.finish().expect("nib");
    pm.fill_path(&nib, &white, FillRule::Winding, t, None);
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, 26.0 * s);
    pb.line_to(0.0, 4.0 * s);
    let slit = pb.finish().expect("slit");
    pm.stroke_path(&slit, &red, &round(4.0), t, None);
    let mut pb = PathBuilder::new();
    pb.push_circle(0.0, 2.0 * s, 4.5 * s);
    let hole = pb.finish().expect("hole");
    pm.fill_path(&hole, &red, FillRule::Winding, t, None);
    let cap = rounded_rect(-12.0 * s, -30.0 * s, 12.0 * s, -22.0 * s, 3.0 * s);
    pm.fill_path(&cap, &white, FillRule::Winding, t, None);

    pm.encode_png().expect("png")
}

fn write_ico(path: &PathBuf, sizes: &[u32]) {
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| render_icon(s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (i, &s) in sizes.iter().enumerate() {
        let b = if s >= 256 { 0 } else { s as u8 };
        out.extend_from_slice(&[b, b, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(pngs[i].len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += pngs[i].len() as u32;
    }
    for p in &pngs {
        out.extend_from_slice(p);
    }
    fs::write(path, out).expect("write ico");
}

/// PDFium is shipped inside the EXE, deflated, and written next to the
/// settings on first start. The DLL comes from scripts/fetch-pdfium.ps1.
fn pack_pdfium(out: &std::path::Path) {
    let dll = PathBuf::from("third_party/pdfium/pdfium.dll");
    println!("cargo:rerun-if-changed=third_party/pdfium/pdfium.dll");
    let bytes = fs::read(&dll).unwrap_or_else(|_| {
        panic!(
            "third_party/pdfium/pdfium.dll is missing: run \
             powershell -ExecutionPolicy Bypass -File scripts\\fetch-pdfium.ps1"
        )
    });
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(&bytes).expect("deflate");
    let packed = enc.finish().expect("deflate");
    fs::write(out.join("pdfium.dll.deflate"), packed).expect("write pdfium");
    // A short fingerprint names the extracted copy, so an update never loads
    // an older library.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in &bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    fs::write(
        out.join("pdfium_info.rs"),
        format!(
            "pub const PDFIUM_SIZE: usize = {};\npub const PDFIUM_HASH: &str = \"{:016x}\";\n",
            bytes.len(),
            h
        ),
    )
    .expect("write info");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    pack_pdfium(&out);
    let ico = out.join("pdfkitforge.ico");
    write_ico(&ico, &[16, 20, 24, 32, 40, 48, 64, 256]);
    let png = render_icon(256);
    fs::write(out.join("icon-256.png"), &png).expect("write png");
    let docs_png = PathBuf::from("docs/assets/pdfkitforge-icon.png");
    if fs::read(&docs_png).ok().as_deref() != Some(&png[..]) {
        let _ = fs::create_dir_all("docs/assets");
        let _ = fs::write(&docs_png, &png);
    }
    // The installer needs the .ico at a fixed place.
    let _ = fs::copy(&ico, "res/pdfkitforge.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ver = env::var("CARGO_PKG_VERSION").expect("version");
    let parts: Vec<u16> = ver
        .split(['.', '-'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let (ma, mi, pa) = (
        parts[0],
        parts.get(1).copied().unwrap_or(0),
        parts.get(2).copied().unwrap_or(0),
    );
    let ver4 = format!("{ma}.{mi}.{pa}.0");
    println!("cargo:rerun-if-changed=res/pdfkitforge.manifest.in");
    let manifest = fs::read_to_string("res/pdfkitforge.manifest.in")
        .expect("manifest")
        .replace("@VERSION4@", &ver4);
    let manifest_path = out.join("pdfkitforge.manifest");
    fs::write(&manifest_path, manifest).expect("write manifest");
    let esc = |p: &PathBuf| p.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{ico}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {ma},{mi},{pa},0
PRODUCTVERSION {ma},{mi},{pa},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Zheer Khalid (zheer.dev)"
      VALUE "FileDescription", "PDFKitForge PDF viewer and toolkit"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "PDFKitForge"
      VALUE "LegalCopyright", "Copyright (c) 2026 Zheer Khalid. MIT License."
      VALUE "OriginalFilename", "PDFKitForge.exe"
      VALUE "ProductName", "PDFKitForge"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = esc(&ico),
        manifest = esc(&manifest_path),
    );
    let rc_path = out.join("pdfkitforge.rc");
    fs::write(&rc_path, rc).expect("write rc");
    embed_resource::compile(&rc_path, embed_resource::NONE);
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}
