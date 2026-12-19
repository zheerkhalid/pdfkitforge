//! Printing through the standard Windows print dialog. Pages are rendered by
//! the PDF engine at the printer's resolution (up to 300 dpi) and sent to the
//! printer as pictures, which works the same on every printer driver.

use crate::pdfium::{Document, RenderOpts, RenderRequest};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows::Win32::UI::Controls::Dialogs::*;

/// How a page is sized on the paper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fit {
    /// Shrink or enlarge to the printable area.
    Fit,
    /// Actual size (large pages are cut off).
    Actual,
    /// Actual size, but shrink pages that are too large.
    ShrinkOnly,
}

/// What the dialog returned.
pub struct Job {
    hdc: HDC,
    pub pages: Vec<usize>,
    pub copies: u32,
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the DC came from PrintDlgEx and is only deleted here.
        unsafe {
            let _ = DeleteDC(self.hdc);
        }
    }
}

/// Shows the print dialog. `current` is the page shown in the viewer.
/// Returns None if the user cancelled.
pub fn choose(owner: isize, page_count: usize, current: usize) -> Result<Option<Job>, String> {
    let mut ranges = [PRINTPAGERANGE { nFromPage: 1, nToPage: page_count as u32 }; 32];
    let mut pd = PRINTDLGEXW {
        lStructSize: std::mem::size_of::<PRINTDLGEXW>() as u32,
        hwndOwner: HWND(owner as *mut _),
        Flags: PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
        nPageRanges: 0,
        nMaxPageRanges: ranges.len() as u32,
        lpPageRanges: ranges.as_mut_ptr(),
        nMinPage: 1,
        nMaxPage: page_count.max(1) as u32,
        nCopies: 1,
        nStartPage: START_PAGE_GENERAL,
        ..Default::default()
    };
    // SAFETY: pd is fully initialised and the range buffer outlives the call.
    unsafe { PrintDlgExW(&mut pd) }.map_err(|e| format!("The print dialog could not be shown: {e}"))?;
    // SAFETY: the dialog allocated these; we free them.
    unsafe {
        if !pd.hDevMode.is_invalid() {
            let _ = windows::Win32::Foundation::GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_invalid() {
            let _ = windows::Win32::Foundation::GlobalFree(pd.hDevNames);
        }
    }
    if pd.dwResultAction != PD_RESULT_PRINT || pd.hDC.is_invalid() {
        if !pd.hDC.is_invalid() {
            // SAFETY: DC from the dialog.
            unsafe {
                let _ = DeleteDC(pd.hDC);
            }
        }
        return Ok(None);
    }
    let flags = pd.Flags;
    let pages = if flags.0 & PD_CURRENTPAGE.0 != 0 {
        vec![current.min(page_count.saturating_sub(1))]
    } else if flags.0 & PD_PAGENUMS.0 != 0 {
        pages_from_ranges(&ranges[..pd.nPageRanges as usize], page_count)
    } else {
        (0..page_count).collect()
    };
    Ok(Some(Job { hdc: pd.hDC, pages, copies: pd.nCopies.max(1) }))
}

/// Turns the dialog's 1-based ranges into page indexes.
pub fn pages_from_ranges(ranges: &[PRINTPAGERANGE], page_count: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for r in ranges {
        let (a, b) = (r.nFromPage.min(r.nToPage), r.nFromPage.max(r.nToPage));
        for p in a.max(1)..=b.min(page_count as u32) {
            out.push(p as usize - 1);
        }
    }
    out
}

/// Where a page goes on the paper: (x, y, w, h) in device pixels and whether
/// it is turned a quarter to match the paper.
pub fn place(page_pt: (f32, f32), area_px: (i32, i32), dpi: (i32, i32), fit: Fit) -> ((i32, i32, i32, i32), bool) {
    let (mut pw, mut ph) = page_pt;
    let (aw, ah) = (area_px.0 as f32, area_px.1 as f32);
    // Landscape page on portrait paper (or the other way round): turn it.
    let turn = (pw > ph) != (aw > ah) && (pw - ph).abs() > 1.0;
    if turn {
        std::mem::swap(&mut pw, &mut ph);
    }
    let natural = (pw / 72.0 * dpi.0 as f32, ph / 72.0 * dpi.1 as f32);
    let k_fit = (aw / natural.0).min(ah / natural.1);
    let k = match fit {
        Fit::Fit => k_fit,
        Fit::Actual => 1.0,
        Fit::ShrinkOnly => k_fit.min(1.0),
    };
    let (w, h) = ((natural.0 * k).round() as i32, (natural.1 * k).round() as i32);
    (((area_px.0 - w) / 2, (area_px.1 - h) / 2, w, h), turn)
}

/// Prints the job. `progress(done, total)`; returning false cancels.
pub fn print(doc: &Document, job: &Job, title: &str, fit: Fit, grayscale: bool, mut progress: impl FnMut(usize, usize) -> bool) -> Result<(), String> {
    let hdc = job.hdc;
    // SAFETY: GDI calls on a valid printer DC owned by `job`.
    unsafe {
        let area = (GetDeviceCaps(hdc, HORZRES), GetDeviceCaps(hdc, VERTRES));
        let dpi = (GetDeviceCaps(hdc, LOGPIXELSX).max(72), GetDeviceCaps(hdc, LOGPIXELSY).max(72));
        let name = crate::pdfium::wide(title);
        let di = DOCINFOW { cbSize: std::mem::size_of::<DOCINFOW>() as i32, lpszDocName: windows::core::PCWSTR(name.as_ptr()), ..Default::default() };
        if StartDocW(hdc, &di) <= 0 {
            return Err("The printer did not accept the document.".into());
        }
        let total = job.pages.len() * job.copies as usize;
        let mut done = 0;
        for _ in 0..job.copies {
            for &p in &job.pages {
                if !progress(done, total) {
                    AbortDoc(hdc);
                    return Err("Printing was cancelled.".into());
                }
                let page = doc.page(p)?;
                let (w_pt, h_pt) = (page.width(), page.height());
                let ((x, y, w, h), turn) = place((w_pt, h_pt), area, dpi, fit);
                // Render at the printed size, at most 300 dpi.
                let max_scale = 300.0 / 72.0;
                let target = if turn { h as f32 / w_pt } else { w as f32 / w_pt };
                let scale = target.min(max_scale).max(0.2);
                let img = page.render(&RenderRequest { scale, region: None, opts: RenderOpts { annotations: true, printing: true, grayscale } })?;
                drop(page);
                let img = if turn { rotate_cw(&img) } else { img };
                // RGBA -> BGRA bottom-up DIB (negative height = top-down).
                let mut bgra = img.pixels.clone();
                for px in bgra.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: img.width as i32,
                        biHeight: -(img.height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                if StartPage(hdc) <= 0 {
                    AbortDoc(hdc);
                    return Err("The printer stopped.".into());
                }
                SetStretchBltMode(hdc, HALFTONE);
                StretchDIBits(hdc, x, y, w, h, 0, 0, img.width as i32, img.height as i32, Some(bgra.as_ptr() as *const _), &bmi, DIB_RGB_COLORS, SRCCOPY);
                if EndPage(hdc) <= 0 {
                    AbortDoc(hdc);
                    return Err("The printer stopped.".into());
                }
                done += 1;
            }
        }
        EndDoc(hdc);
        progress(total, total);
    }
    Ok(())
}

fn rotate_cw(img: &crate::pdfium::Rgba) -> crate::pdfium::Rgba {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let s = (y * w + x) * 4;
            // (x, y) -> (h-1-y, x) in a h-wide image.
            let d = (x * h + (h - 1 - y)) * 4;
            out[d..d + 4].copy_from_slice(&img.pixels[s..s + 4]);
        }
    }
    crate::pdfium::Rgba { width: h as u32, height: w as u32, pixels: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Nothing is sent to a printer in tests: only the page maths is checked.
    #[test]
    fn placement_and_ranges() {
        // A4 page on A4-ish paper at 600 dpi, printable 4800x6800.
        let ((x, y, w, h), turn) = place((595.0, 842.0), (4800, 6800), (600, 600), Fit::Fit);
        assert!(!turn);
        assert!(w <= 4800 && h <= 6800 && x >= 0 && y >= 0);
        assert!((w as f32 / h as f32 - 595.0 / 842.0).abs() < 0.01);
        // Landscape page is turned.
        let (_, turn) = place((842.0, 595.0), (4800, 6800), (600, 600), Fit::Fit);
        assert!(turn);
        // Actual size of a small page is not enlarged.
        let ((_, _, w, _), _) = place((200.0, 300.0), (4800, 6800), (600, 600), Fit::ShrinkOnly);
        assert_eq!(w, (200.0f32 / 72.0 * 600.0).round() as i32);
        let r = [PRINTPAGERANGE { nFromPage: 2, nToPage: 3 }, PRINTPAGERANGE { nFromPage: 9, nToPage: 12 }];
        assert_eq!(pages_from_ranges(&r, 10), vec![1, 2, 8, 9]);
        let img = crate::pdfium::Rgba { width: 2, height: 1, pixels: vec![1, 1, 1, 1, 2, 2, 2, 2] };
        let r = rotate_cw(&img);
        assert_eq!((r.width, r.height), (1, 2));
        assert_eq!(r.pixels[4], 2);
    }
}
