//! Small Windows helpers: the console for command-line use, opening things
//! with their default program, showing a file in Explorer, and the
//! single-instance guard.

use std::path::Path;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Writes a file without ever leaving a half-written one in its place: the
/// bytes go to a new temporary file in the same folder, are flushed to the
/// disk, and only then does the temporary file replace the target. If
/// anything fails the original file is untouched and the temporary file is
/// removed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let mut attempt = 0;
    let (tmp, mut f) = loop {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}-{n}.pdfkitforge-tmp", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => attempt += 1,
            Err(e) => return Err(e),
        }
    };
    let written = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// `name<suffix>.ext` in `dir`, not overwriting anything.
pub fn free_name(dir: &Path, stem: &str, suffix: &str, ext: &str) -> std::path::PathBuf {
    let mut p = dir.join(format!("{stem}{suffix}.{ext}"));
    let mut k = 2;
    while p.exists() {
        p = dir.join(format!("{stem}{suffix} ({k}).{ext}"));
        k += 1;
    }
    p
}

/// NUL-terminated UTF-16 copy of a string.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn std_handle_usable(which: STD_HANDLE) -> bool {
    match GetStdHandle(which) {
        Ok(h) => !h.0.is_null() && !h.is_invalid(),
        Err(_) => false,
    }
}

/// The release build is a windowed program without a console. When it is
/// started from a terminal for a command (`--show`, `--clean`, `--selftest`),
/// this connects its output to that terminal. Redirected output is left alone.
pub fn attach_parent_console() {
    // SAFETY: console API calls with constant arguments; a handle opened here
    // is handed over to the process's standard handle table.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if std_handle_usable(which) {
                continue;
            }
            if let Ok(console) = CreateFileW(
                w!("CONOUT$"),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                HANDLE::default(),
            ) {
                let _ = SetStdHandle(which, console);
            }
        }
    }
}

fn shell_open(file: &str, params: &str) -> Result<(), String> {
    let f = wide(file);
    let p = wide(params);
    // SAFETY: NUL-terminated strings that outlive the call.
    let r = unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(f.as_ptr()),
            if params.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(p.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if r.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open \"{file}\"."))
    }
}

/// Opens a file, folder or web address with its default program. Web
/// addresses are only ever opened when the user clicks something.
pub fn open(target: &str) -> Result<(), String> {
    shell_open(target, "")
}

/// Shows a file selected in an Explorer window.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    shell_open("explorer.exe", &format!("/select,\"{}\"", path.display()))
}

/// Holds the named mutex that marks the running window.
pub struct InstanceGuard(HANDLE);

// SAFETY: a mutex handle may be closed from any thread.
unsafe impl Send for InstanceGuard {}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: the handle was created by `single_instance` and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Claims a named mutex. `None` means another PDFKitForge window holds it.
pub fn single_instance(name: &str) -> Option<InstanceGuard> {
    let name = wide(name);
    // SAFETY: creating a named mutex; the name outlives the call.
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(InstanceGuard(handle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_guard() {
        let name = format!("PDFKitForge.Test.{}", std::process::id());
        let first = single_instance(&name);
        assert!(first.is_some());
        assert!(single_instance(&name).is_none());
        drop(first);
        assert!(single_instance(&name).is_some());
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("pkf-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("doc.pdf");
        std::fs::write(&f, b"old contents").unwrap();
        write_atomic(&f, b"new contents").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new contents");
        // A failed write (target is a folder) keeps everything as it was.
        let sub = dir.join("folder.pdf");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(write_atomic(&sub, b"x").is_err());
        assert!(sub.is_dir());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("pdfkitforge-tmp")).collect();
        assert!(left.is_empty(), "temporary files left behind");
        // A missing folder fails without creating anything.
        assert!(write_atomic(&dir.join("nope").join("a.pdf"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
