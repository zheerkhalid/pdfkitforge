//! Command-line use: help text and a few tasks that run without a window.

use crate::pdf::{self, compress, organize};
use crate::pdfium::{self, Document};
use std::path::{Path, PathBuf};

pub const USAGE: &str = concat!("PDFKitForge ", env!("CARGO_PKG_VERSION"), " - a PDF viewer and toolkit for Windows

Usage:
  PDFKitForge [file.pdf ...]          Open PDFs (pictures become a new PDF)
  PDFKitForge --demo                  Try it with invented documents

Tasks without a window (originals are never changed):
  --merge OUT.pdf IN1 IN2 ...         Merge PDFs and pictures into OUT.pdf
  --compress IN.pdf OUT.pdf [light|balanced|strong]
                                      Smaller copy, pictures recompressed
  --text IN.pdf OUT.txt               Save the text of every page (UTF-8)
  --info IN.pdf                       Page count, size, title, protection
  --password PW                       Password for a protected IN file

Other:
  --register-menu / --unregister-menu Add or remove the Explorer entries
                                      \"Open with PDFKitForge\" and
                                      \"Merge with PDFKitForge\" for PDF files
  --selftest                          Check the program on generated files
  --help                              This text

Exit code 0 means success, 1 an error, 2 wrong arguments.");

/// Runs a window-less task if the arguments ask for one.
pub fn run(args: &[String]) -> Option<i32> {
    let task = ["--merge", "--compress", "--text", "--info"].into_iter().find(|t| args.iter().any(|a| a == t))?;
    crate::sys::attach_parent_console();
    let password = args.iter().position(|a| a == "--password").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    // The values after the task flag, without other flags and their values.
    let start = args.iter().position(|a| a == task).unwrap_or(0) + 1;
    let mut rest = Vec::new();
    let mut k = start;
    while k < args.len() {
        if args[k] == "--password" {
            k += 2;
            continue;
        }
        if args[k].starts_with("--") {
            break;
        }
        rest.push(args[k].clone());
        k += 1;
    }
    let r = match task {
        "--merge" => merge(&rest, &password),
        "--compress" => compress_cmd(&rest, &password),
        "--text" => text(&rest, &password),
        _ => info(&rest, &password),
    };
    Some(match r {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err((code, e)) => {
            eprintln!("{e}");
            code
        }
    })
}

type Res = Result<String, (i32, String)>;

fn usage_err(what: &str) -> (i32, String) {
    (2, format!("{what}\nRun PDFKitForge --help for the usage."))
}

fn open(path: &Path, password: &str) -> Result<Document, (i32, String)> {
    let bytes = std::fs::read(path).map_err(|e| (1, format!("{}: {e}", path.display())))?;
    Document::open(bytes, password).map_err(|e| (1, format!("{}: {e}", path.display())))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), (i32, String)> {
    crate::sys::write_atomic(path, bytes).map_err(|e| (1, format!("{}: {e}", path.display())))
}

fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn is_image(p: &Path) -> bool {
    matches!(p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "webp"))
}

fn merge(rest: &[String], password: &str) -> Res {
    if rest.len() < 2 {
        return Err(usage_err("--merge needs the output file and at least one input."));
    }
    let out = PathBuf::from(&rest[0]);
    let inputs: Vec<PathBuf> = rest[1..].iter().map(PathBuf::from).collect();
    if inputs.iter().any(|i| same(i, &out)) {
        return Err((1, "The output must not be one of the inputs.".into()));
    }
    let _g = pdfium::lock();
    let mut sources = Vec::new();
    for f in &inputs {
        let bytes = if is_image(f) {
            organize::images_to_pdf(std::slice::from_ref(f), organize::ImagePage::FitImage, 0.0).map_err(|e| (1, e))?
        } else {
            std::fs::read(f).map_err(|e| (1, format!("{}: {e}", f.display())))?
        };
        let label = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        sources.push(organize::Source { bytes, password: password.to_string(), label, pages: Vec::new() });
    }
    let bytes = organize::merge(sources, true).map_err(|e| (1, e))?;
    write(&out, &bytes)?;
    Ok(format!("Merged {} files into {} ({})", inputs.len(), out.display(), pdf::human_size(bytes.len() as u64)))
}

fn compress_cmd(rest: &[String], password: &str) -> Res {
    if rest.len() < 2 {
        return Err(usage_err("--compress needs the input and the output file."));
    }
    let (inp, out) = (PathBuf::from(&rest[0]), PathBuf::from(&rest[1]));
    if same(&inp, &out) {
        return Err((1, "The output must be a different file.".into()));
    }
    let preset = match rest.get(2).map(|s| s.to_lowercase()).as_deref() {
        None | Some("balanced") => compress::Preset::Balanced,
        Some("light") => compress::Preset::Light,
        Some("strong") => compress::Preset::Strong,
        Some(o) => return Err(usage_err(&format!("Unknown level \"{o}\" (light, balanced or strong)."))),
    };
    let _g = pdfium::lock();
    let plain = open(&inp, password)?.save(true).map_err(|e| (1, e))?;
    let o = compress::compress(&plain, &preset.options()).map_err(|e| (1, e))?;
    write(&out, &o.bytes)?;
    Ok(format!("{} -> {} ({} of {} pictures changed)", pdf::human_size(o.before), pdf::human_size(o.after), o.images_changed, o.images_total))
}

fn text(rest: &[String], password: &str) -> Res {
    if rest.len() < 2 {
        return Err(usage_err("--text needs the input and the output file."));
    }
    let (inp, out) = (PathBuf::from(&rest[0]), PathBuf::from(&rest[1]));
    if same(&inp, &out) {
        return Err((1, "The output must be a different file.".into()));
    }
    let _g = pdfium::lock();
    let doc = open(&inp, password)?;
    let n = doc.page_count();
    let t = pdf::convert::to_text(&doc, &(0..n).collect::<Vec<_>>()).map_err(|e| (1, e))?;
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(t.as_bytes());
    write(&out, &b)?;
    Ok(format!("Saved the text of {n} pages to {}", out.display()))
}

fn info(rest: &[String], password: &str) -> Res {
    let Some(inp) = rest.first().map(PathBuf::from) else {
        return Err(usage_err("--info needs a file."));
    };
    let size = std::fs::metadata(&inp).map(|m| m.len()).unwrap_or(0);
    let _g = pdfium::lock();
    let doc = open(&inp, password)?;
    let mut lines = vec![format!("File: {}", inp.display()), format!("Size: {}", pdf::human_size(size)), format!("Pages: {}", doc.page_count())];
    for key in ["Title", "Author", "Subject", "Creator", "Producer"] {
        let v = doc.meta(key);
        if !v.is_empty() {
            lines.push(format!("{key}: {v}"));
        }
    }
    lines.push(format!("Protected: {}", if doc.is_encrypted() { "yes" } else { "no" }));
    Ok(lines.join("\n"))
}
