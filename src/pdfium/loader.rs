//! Finding and loading pdfium.dll.
//!
//! PDFKitForge carries PDFium inside its EXE (deflated, about 3 MB) so that
//! the single-file download works. On first start the library is written to
//! `%LOCALAPPDATA%\PDFKitForge\runtime\pdfium-<fingerprint>.dll` and loaded
//! from there. A `pdfium.dll` next to the EXE takes precedence (for testing a
//! newer build).

use super::ffi::{self, Api};
use std::io::Read;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/pdfium_info.rs"));
static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pdfium.dll.deflate"));

fn runtime_dir() -> PathBuf {
    crate::settings::app_dir().join("runtime")
}

fn unpack(to: &Path) -> Result<(), String> {
    let mut bytes = Vec::with_capacity(PDFIUM_SIZE);
    flate2::read::DeflateDecoder::new(PACKED)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("The built-in PDF engine is damaged: {e}"))?;
    if bytes.len() != PDFIUM_SIZE {
        return Err("The built-in PDF engine is damaged.".into());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    // Write under a temporary name, then rename: two windows starting at the
    // same moment never load half a file.
    let tmp = to.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
    if std::fs::rename(&tmp, to).is_err() {
        let _ = std::fs::remove_file(&tmp);
        // Another copy won the race; its file is identical.
        if !to.exists() {
            return Err(format!("Cannot write {}", to.display()));
        }
    }
    Ok(())
}

/// The path of the library to load, unpacking the built-in copy if needed.
pub fn library_path() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("pdfium.dll");
            if beside.is_file() {
                return Ok(beside);
            }
        }
    }
    let target = runtime_dir().join(format!("pdfium-{PDFIUM_HASH}.dll"));
    let ok = std::fs::metadata(&target)
        .map(|m| m.len() as usize == PDFIUM_SIZE)
        .unwrap_or(false);
    if !ok {
        unpack(&target)?;
        // Older versions of the library are no longer needed.
        if let Ok(rd) = std::fs::read_dir(runtime_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if name.starts_with("pdfium-") && p != target {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    Ok(target)
}

pub(super) fn load() -> Result<Api, String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::LibraryLoader::{
        LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    };
    let path = library_path()?;
    let wide: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: loading a DLL by absolute path; the handle is kept for the life
    // of the process (never freed), as the bound functions require.
    unsafe {
        let lib = LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
        .map_err(|e| format!("Cannot load the PDF engine ({}): {e}", path.display()))?;
        ffi::bind(lib)
    }
}
