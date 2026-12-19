//! Conversions: pages to PNG/JPEG, text extraction, and Office documents to
//! PDF through Microsoft Office or LibreOffice when one is installed.

use crate::pdfium::{Document, RenderOpts, RenderRequest};
use std::path::{Path, PathBuf};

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
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let digits = (doc.page_count().max(1) as f32).log10().floor() as usize + 1;
    let mut out = Vec::new();
    for (i, &p) in pages.iter().enumerate() {
        progress(i, pages.len());
        let img = render_page(doc, p, dpi)?;
        let ext = if format == ImageFormat::Png { "png" } else { "jpg" };
        let path = dir.join(format!("{base}-{:0digits$}.{ext}", p + 1, digits = digits));
        match format {
            ImageFormat::Png => img.save_with_format(&path, image::ImageFormat::Png),
            ImageFormat::Jpeg => {
                let f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
                let mut w = std::io::BufWriter::new(f);
                image::DynamicImage::ImageRgb8(img)
                    .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality.clamp(30, 100)))
            }
        }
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
pub fn office_to_pdf(conv: &OfficeConverter, input: &Path, out: &Path) -> Result<(), String> {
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
            let status = hidden(
                std::process::Command::new(exe)
                    .arg("--headless")
                    .arg("--norestore")
                    .arg("--convert-to")
                    .arg("pdf")
                    .arg("--outdir")
                    .arg(&tmp)
                    .arg(input),
            )
            .status()
            .map_err(|e| format!("LibreOffice could not be started: {e}"))?;
            let made = tmp.join(input.with_extension("pdf").file_name().unwrap_or_default());
            if !status.success() || !made.is_file() {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err("LibreOffice could not convert the file.".into());
            }
            std::fs::copy(&made, out).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(&tmp);
            Ok(())
        }
        OfficeConverter::MsOffice => {
            // Paths go in through the environment, never into the script text.
            let script = match ext.as_str() {
                "xls" | "xlsx" | "ods" | "csv" => {
                    "$ErrorActionPreference='Stop'; $a = New-Object -ComObject Excel.Application; $a.DisplayAlerts = $false; try { $d = $a.Workbooks.Open($env:PKF_IN, 0, $true); $d.ExportAsFixedFormat(0, $env:PKF_OUT); $d.Close($false) } finally { $a.Quit() }"
                }
                "ppt" | "pptx" | "odp" => {
                    "$ErrorActionPreference='Stop'; $a = New-Object -ComObject PowerPoint.Application; try { $d = $a.Presentations.Open($env:PKF_IN, $true, $false, $false); $d.SaveAs($env:PKF_OUT, 32); $d.Close() } finally { $a.Quit() }"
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
            let start = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if start.elapsed().as_secs() > 120 => {
                        let _ = child.kill();
                        return Err("Microsoft Office did not finish within two minutes.".into());
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
                    Err(e) => return Err(e.to_string()),
                }
            }
            if out.is_file() {
                Ok(())
            } else {
                Err("Microsoft Office could not convert the file.".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::text_pdf;
    use crate::pdfium::lock;

    #[test]
    fn images_and_text() {
        let _g = lock();
        let doc = Document::open(text_pdf(&[&["First page"], &["Second page"]]), "").unwrap();
        let dir = std::env::temp_dir().join(format!("pkf-conv-{}", std::process::id()));
        let files = to_images(&doc, &[0, 1], 72.0, ImageFormat::Png, 90, &dir, "doc", |_, _| {}).unwrap();
        assert_eq!(files.len(), 2);
        let img = image::open(&files[0]).unwrap();
        assert_eq!((img.width(), img.height()), (612, 792));
        let j = to_images(&doc, &[1], 150.0, ImageFormat::Jpeg, 80, &dir, "doc", |_, _| {}).unwrap();
        assert!(j[0].to_string_lossy().ends_with("doc-2.jpg"));
        let t = to_text(&doc, &[0, 1]).unwrap();
        assert!(t.contains("First page") && t.contains('\u{000C}') && t.contains("Second page"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
