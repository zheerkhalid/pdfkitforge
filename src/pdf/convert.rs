//! Conversions: pages to PNG/JPEG, text extraction, and Office documents to
//! PDF through Microsoft Office or LibreOffice when one is installed.

use crate::pdfium::{Document, RenderOpts, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

/// Renders one page at `dpi` (to RGB).
pub fn render_page(doc: &Document, page: usize, dpi: f32) -> Result<image::RgbImage, String> {
    let p = doc.page(page)?;
    let scale = dpi / 72.0;
    // Guard against absurd sizes (posters at high dpi).
    let max_px = 12_000.0;
    let scale = scale.min(max_px / p.width().max(p.height()).max(1.0));
    let img = p.render(&RenderRequest { scale, region: None, opts: RenderOpts { annotations: true, printing: true, grayscale: false } })?;
    let rgb: Vec<u8> = img.pixels.as_chunks::<4>().0.iter().flat_map(|px| [px[0], px[1], px[2]]).collect();
    image::RgbImage::from_raw(img.width, img.height, rgb).ok_or_else(|| "The page image could not be made.".into())
}

/// Saves pages as images named `<base>-<n>.png` in `dir`. Returns the files.
#[allow(clippy::too_many_arguments)]
pub fn to_images(
    doc: &Document,
    pages: &[usize],
    dpi: f32,
    format: ImageFormat,
    quality: u8,
    dir: &Path,
    base: &str,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let digits = (doc.page_count().max(1) as f32).log10().floor() as usize + 1;
    let mut out = Vec::new();
    for (i, &p) in pages.iter().enumerate() {
        if !progress(i, pages.len()) {
            return Err(format!("Stopped after {i} of {} pictures.", pages.len()));
        }
        let img = render_page(doc, p, dpi)?;
        let ext = if format == ImageFormat::Png { "png" } else { "jpg" };
        // Never over a picture that is there already: it may be the scan the
        // PDF was made from.
        let path = crate::sys::free_name(dir, &format!("{base}-{:0digits$}", p + 1), "", ext);
        let mut bytes = std::io::Cursor::new(Vec::new());
        match format {
            ImageFormat::Png => img.write_to(&mut bytes, image::ImageFormat::Png),
            ImageFormat::Jpeg => {
                image::DynamicImage::ImageRgb8(img).write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality.clamp(30, 100)))
            }
        }
        .map_err(|e| e.to_string())
        .and_then(|_| crate::sys::write_atomic(&path, bytes.get_ref()).map_err(|e| e.to_string()))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        out.push(path);
    }
    progress(pages.len(), pages.len());
    Ok(out)
}

/// The text of the given pages, pages separated by a blank line and a form feed.
pub fn to_text(doc: &Document, pages: &[usize]) -> Result<String, String> {
    let mut out = String::new();
    for (i, &p) in pages.iter().enumerate() {
        if i > 0 {
            out.push_str("\r\n\u{000C}\r\n");
        }
        let page = doc.page(p)?;
        let t = page.text()?.text();
        out.push_str(t.trim_end());
    }
    Ok(out)
}

/// A program that can turn Office documents into PDF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfficeConverter {
    /// Microsoft Office (Word, Excel, PowerPoint) through automation.
    MsOffice,
    /// LibreOffice in headless mode.
    LibreOffice(PathBuf),
}

impl OfficeConverter {
    pub fn name(&self) -> &'static str {
        match self {
            OfficeConverter::MsOffice => "Microsoft Office",
            OfficeConverter::LibreOffice(_) => "LibreOffice",
        }
    }
}

/// File types the converters accept.
pub const OFFICE_EXTS: [&str; 12] = ["doc", "docx", "rtf", "odt", "txt", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp"];

/// Finds an installed converter (Office first, then LibreOffice).
pub fn find_office() -> Option<OfficeConverter> {
    use winreg::enums::HKEY_CLASSES_ROOT;
    let hkcr = winreg::RegKey::predef(HKEY_CLASSES_ROOT);
    if hkcr.open_subkey("Word.Application\\CLSID").is_ok() {
        return Some(OfficeConverter::MsOffice);
    }
    let mut dirs = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(d) = std::env::var_os(var) {
            dirs.push(PathBuf::from(d));
        }
    }
    for d in dirs {
        let p = d.join("LibreOffice\\program\\soffice.exe");
        if p.is_file() {
            return Some(OfficeConverter::LibreOffice(p));
        }
    }
    None
}

fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

/// Converts an Office document to `out` (PDF). Runs the converter hidden and
/// waits up to two minutes.
pub fn office_to_pdf(conv: &OfficeConverter, input: &Path, out: &Path, stop: &AtomicBool) -> Result<(), String> {
    let ext = input
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !OFFICE_EXTS.contains(&ext.as_str()) {
        return Err(format!("{} files cannot be converted.", ext.to_uppercase()));
    }
    let _ = std::fs::remove_file(out);
    match conv {
        OfficeConverter::LibreOffice(exe) => {
            let tmp = std::env::temp_dir().join(format!("pkf-office-{}", std::process::id()));
            std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let mut child = hidden(
                std::process::Command::new(exe)
                    .arg("--headless")
                    .arg("--norestore")
                    .arg("--convert-to")
                    .arg("pdf")
                    .arg("--outdir")
                    .arg(&tmp)
                    .arg(input),
            )
            .spawn()
            .map_err(|e| format!("LibreOffice could not be started: {e}"))?;
            let ended = wait_for(&mut child, "LibreOffice", stop);
            let made = tmp.join(input.with_extension("pdf").file_name().unwrap_or_default());
            let r = ended.and_then(|ok| {
                if !ok || !made.is_file() {
                    return Err("LibreOffice could not convert the file.".into());
                }
                std::fs::copy(&made, out).map(|_| ()).map_err(|e| e.to_string())
            });
            let _ = std::fs::remove_dir_all(&tmp);
            r
        }
        OfficeConverter::MsOffice => {
            // Paths go in through the environment, never into the script text.
            let script = match ext.as_str() {
                "xls" | "xlsx" | "ods" | "csv" => {
                    "$ErrorActionPreference='Stop'; $a = New-Object -ComObject Excel.Application; $a.DisplayAlerts = $false; try { $d = $a.Workbooks.Open($env:PKF_IN, 0, $true); $d.ExportAsFixedFormat(0, $env:PKF_OUT); $d.Close($false) } finally { $a.Quit() }"
                }
                "ppt" | "pptx" | "odp" => {
                    // PowerPoint runs only once: this may be the user's own,
                    // which must stay open.
                    "$ErrorActionPreference='Stop'; $a = New-Object -ComObject PowerPoint.Application; try { $d = $a.Presentations.Open($env:PKF_IN, $true, $false, $false); $d.SaveAs($env:PKF_OUT, 32); $d.Close() } finally { if ($a.Presentations.Count -eq 0) { $a.Quit() } }"
                }
                _ => {
                    "$ErrorActionPreference='Stop'; $a = New-Object -ComObject Word.Application; $a.Visible = $false; $a.DisplayAlerts = 0; try { $d = $a.Documents.Open($env:PKF_IN, $false, $true, $false); $d.ExportAsFixedFormat($env:PKF_OUT, 17); $d.Close(0) } finally { $a.Quit() }"
                }
            };
            let mut child = hidden(
                std::process::Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
                    .env("PKF_IN", input)
                    .env("PKF_OUT", out)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null()),
            )
            .spawn()
            .map_err(|e| format!("Microsoft Office could not be started: {e}"))?;
            wait_for(&mut child, "Microsoft Office", stop)?;
            if out.is_file() {
                Ok(())
            } else {
                Err("Microsoft Office could not convert the file.".into())
            }
        }
    }
}

/// Waits for a converter, at most two minutes; whether it ended well.
fn wait_for(child: &mut std::process::Child, name: &str, stop: &AtomicBool) -> Result<bool, String> {
    let start = std::time::Instant::now();
    let why = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if stop.load(Ordering::Relaxed) => break "Stopped.".to_string(),
            Ok(None) if start.elapsed().as_secs() > 120 => break format!("{name} did not finish within two minutes."),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_converter_that_hangs_can_be_stopped() {
        let mut child = hidden(std::process::Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null())).spawn().unwrap();
        let t = std::time::Instant::now();
        assert_eq!(wait_for(&mut child, "Test", &AtomicBool::new(true)), Err("Stopped.".into()));
        assert!(t.elapsed().as_secs() < 10);
        let mut child = hidden(std::process::Command::new("cmd").args(["/c", "exit 3"])).spawn().unwrap();
        assert_eq!(wait_for(&mut child, "Test", &AtomicBool::new(false)), Ok(false));
    }
    use crate::pdf::testutil::text_pdf;
    use crate::pdfium::lock;

    #[test]
    fn images_and_text() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["First page"], &["Second page"]]), "").unwrap();
        let dir = std::env::temp_dir().join(format!("pkf-conv-{}", std::process::id()));
        let files = to_images(&doc, &[0, 1], 72.0, ImageFormat::Png, 90, &dir, "doc", |_, _| true).unwrap();
        assert_eq!(files.len(), 2);
        let img = image::open(&files[0]).unwrap();
        assert_eq!((img.width(), img.height()), (612, 792));
        // The same again keeps the first pictures; stopping ends early.
        std::fs::write(&files[0], b"my scan").unwrap();
        let again = to_images(&doc, &[0], 72.0, ImageFormat::Png, 90, &dir, "doc", |_, _| true).unwrap();
        assert_ne!(again[0], files[0]);
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"my scan");
        let e = to_images(&doc, &[0, 1], 72.0, ImageFormat::Png, 90, &dir, "stop", |i, _| i < 1).unwrap_err();
        assert!(e.contains("1 of 2") && !dir.join("stop-2.png").exists(), "{e}");
        let j = to_images(&doc, &[1], 150.0, ImageFormat::Jpeg, 80, &dir, "doc", |_, _| true).unwrap();
        assert!(j[0].to_string_lossy().ends_with("doc-2.jpg"));
        let t = to_text(&doc, &[0, 1]).unwrap();
        assert!(t.contains("First page") && t.contains('\u{000C}') && t.contains("Second page"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
