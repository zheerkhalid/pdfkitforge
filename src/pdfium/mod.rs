//! Safe wrappers over PDFium: documents, pages, text, objects, annotations
//! and forms.
//!
//! PDFium is not thread-safe. Every use must hold the guard from [`lock`];
//! the engine thread takes it for each job and tests take it for their run.

pub mod ffi;
mod loader;

use ffi::*;
use std::ffi::{c_int, c_ulong, c_void, CString};
use std::sync::{Mutex, MutexGuard};

static LOCK: Mutex<()> = Mutex::new(());

/// Serialises all use of PDFium.
pub fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn api() -> &'static Api {
    // Callers reach this only after `available()` succeeded (Document::open
    // and friends check it), so the library is loaded.
    ffi::api().expect("PDF engine")
}

/// Loads the library if needed; the error explains what went wrong.
pub fn available() -> Result<(), String> {
    ffi::api().map(|_| ())
}

/// NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Reads a UTF-16 string from a "call once for the size, once for the data"
/// function that reports its size in bytes.
fn read_utf16(f: impl Fn(*mut u16, c_ulong) -> c_ulong) -> String {
    let bytes = f(std::ptr::null_mut(), 0) as usize;
    if bytes < 2 {
        return String::new();
    }
    let mut buf = vec![0u16; bytes / 2 + 1];
    let got = f(buf.as_mut_ptr(), (buf.len() * 2) as c_ulong) as usize;
    let n = (got.min(bytes) / 2).min(buf.len());
    let s = &buf[..n];
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// A rectangle in PDF page space (points, y up).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PdfRect {
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

impl PdfRect {
    pub fn new(left: f32, bottom: f32, right: f32, top: f32) -> PdfRect {
        PdfRect {
            left: left.min(right),
            bottom: bottom.min(top),
            right: left.max(right),
            top: bottom.max(top),
        }
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.top - self.bottom
    }
    pub fn intersects(&self, o: &PdfRect) -> bool {
        self.left < o.right && o.left < self.right && self.bottom < o.top && o.bottom < self.top
    }
    pub fn contains_point(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.bottom && y <= self.top
    }
    /// The share of `self` covered by `o` (0..1).
    pub fn covered_by(&self, o: &PdfRect) -> f32 {
        let w = (self.right.min(o.right) - self.left.max(o.left)).max(0.0);
        let h = (self.top.min(o.top) - self.bottom.max(o.bottom)).max(0.0);
        let area = (self.width() * self.height()).max(1e-6);
        (w * h / area).clamp(0.0, 1.0)
    }
    pub fn union(&self, o: &PdfRect) -> PdfRect {
        PdfRect {
            left: self.left.min(o.left),
            bottom: self.bottom.min(o.bottom),
            right: self.right.max(o.right),
            top: self.top.max(o.top),
        }
    }
    fn to_fs(self) -> FS_RECTF {
        FS_RECTF {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
    fn from_fs(r: FS_RECTF) -> PdfRect {
        PdfRect::new(r.left, r.bottom, r.right, r.top)
    }
}

/// Why a document did not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The file is protected and the password is missing or wrong.
    Password,
    /// Not a PDF, or damaged beyond repair.
    Broken(String),
    /// The PDF engine itself could not be loaded.
    Engine(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Password => write!(f, "This PDF is protected with a password."),
            OpenError::Broken(why) => write!(f, "{why}"),
            OpenError::Engine(why) => write!(f, "{why}"),
        }
    }
}

/// How a page is turned and where its visible area lies: everything needed
/// to map page points to the screen without calling PDFium.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageGeom {
    /// Displayed size in points (after /Rotate).
    pub width: f32,
    pub height: f32,
    /// Quarter turns clockwise (0..=3).
    pub rotation: u8,
    /// The visible area in page space (crop box within the media box).
    pub bbox: PdfRect,
}

impl PageGeom {
    /// Page space (points, y up) to display space (points from the top-left
    /// corner of the shown page, y down).
    pub fn to_display(&self, x: f32, y: f32) -> (f32, f32) {
        let b = &self.bbox;
        match self.rotation {
            1 => (y - b.bottom, x - b.left),
            2 => (b.right - x, y - b.bottom),
            3 => (b.top - y, b.right - x),
            _ => (x - b.left, b.top - y),
        }
    }

    /// The inverse of [`to_display`](Self::to_display).
    pub fn to_page(&self, u: f32, v: f32) -> (f32, f32) {
        let b = &self.bbox;
        match self.rotation {
            1 => (v + b.left, u + b.bottom),
            2 => (b.right - u, v + b.bottom),
            3 => (b.right - v, b.top - u),
            _ => (u + b.left, b.top - v),
        }
    }

    /// A page rectangle in display space: (min_u, min_v, max_u, max_v).
    pub fn rect_to_display(&self, r: &PdfRect) -> [f32; 4] {
        let (a, b) = self.to_display(r.left, r.bottom);
        let (c, d) = self.to_display(r.right, r.top);
        [a.min(c), b.min(d), a.max(c), b.max(d)]
    }

    /// A display rectangle back in page space.
    pub fn rect_to_page(&self, r: [f32; 4]) -> PdfRect {
        let (a, b) = self.to_page(r[0], r[1]);
        let (c, d) = self.to_page(r[2], r[3]);
        PdfRect::new(a, b, c, d)
    }
}

/// An RGBA image (straight alpha, rows top to bottom).
#[derive(Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// One entry of the outline (bookmarks).
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub title: String,
    pub page: Option<usize>,
    /// Target point in page space, when the bookmark names one.
    pub y: Option<f32>,
    pub children: Vec<Outline>,
}

/// Where a link goes.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Page(usize, Option<f32>),
    Uri(String),
}

/// A link area on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub rect: PdfRect,
    pub target: LinkTarget,
}

/// A digital signature found in a document.
#[derive(Clone, Debug, Default)]
pub struct SignatureInfo {
    pub contents: Vec<u8>,
    pub byte_range: Vec<i64>,
    pub sub_filter: String,
    pub reason: String,
    pub time: String,
}

/// A form field on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub page: usize,
    /// Index of the widget annotation on its page.
    pub annot: usize,
    pub kind: FieldKind,
    pub name: String,
    pub tooltip: String,
    pub value: String,
    pub checked: bool,
    pub options: Vec<String>,
    pub selected: Vec<usize>,
    pub read_only: bool,
    pub multiline: bool,
    pub rect: PdfRect,
    pub export_value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    CheckBox,
    Radio,
    ComboBox,
    ListBox,
    Button,
    Signature,
    Unknown,
}

/// A document opened in PDFium. Keeps the bytes it was read from alive.
pub struct Document {
    pub(crate) h: FPDF_DOCUMENT,
    _bytes: Vec<u8>,
    form: Option<Box<FormEnv>>,
    /// Fonts loaded from font files, by (length, hash) of the file, so a font
    /// is embedded once however many times text is added with it.
    fonts: std::cell::RefCell<Vec<(usize, u64, FPDF_FONT)>>,
}

struct FormEnv {
    info: Box<FPDF_FORMFILLINFO>,
    h: FPDF_FORMHANDLE,
}

// SAFETY: the document is only used while holding the PDFium lock; moving
// the handle between threads is fine, using it concurrently is prevented.
unsafe impl Send for Document {}

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: handles created by this document, closed once, form first.
        unsafe {
            if let Some(f) = self.form.take() {
                (api().FPDFDOC_ExitFormFillEnvironment)(f.h);
                drop(f.info);
            }
            for (_, _, f) in self.fonts.borrow_mut().drain(..) {
                (api().FPDFFont_Close)(f);
            }
            (api().FPDF_CloseDocument)(self.h);
        }
    }
}

unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
    // SAFETY: `this` is the first field of a `Writer` (repr C), see `save`.
    let w = &mut *(this as *mut Writer);
    if size > 0 {
        w.out
            .extend_from_slice(std::slice::from_raw_parts(data as *const u8, size as usize));
    }
    1
}

#[repr(C)]
struct Writer {
    fw: FPDF_FILEWRITE,
    out: Vec<u8>,
}

unsafe extern "C" fn local_time(_: *mut FPDF_FORMFILLINFO) -> FPDF_SYSTEMTIME {
    let t = windows::Win32::System::SystemInformation::GetLocalTime();
    FPDF_SYSTEMTIME {
        wYear: t.wYear,
        wMonth: t.wMonth,
        wDayOfWeek: t.wDayOfWeek,
        wDay: t.wDay,
        wHour: t.wHour,
        wMinute: t.wMinute,
        wSecond: t.wSecond,
        wMilliseconds: t.wMilliseconds,
    }
}

unsafe extern "C" fn set_timer(_: *mut FPDF_FORMFILLINFO, _: c_int, _: Option<unsafe extern "C" fn()>) -> c_int {
    // Timers drive caret blinking and JavaScript, neither of which is used.
    0
}

unsafe extern "C" fn kill_timer(_: *mut FPDF_FORMFILLINFO, _: c_int) {}

impl Document {
    /// Opens a PDF from memory. `password` may be empty.
    pub fn open(bytes: Vec<u8>, password: &str) -> Result<Document, OpenError> {
        available().map_err(OpenError::Engine)?;
        if bytes.is_empty() {
            return Err(OpenError::Broken("The file is empty.".into()));
        }
        let pw = CString::new(password.replace('\0', "")).unwrap_or_default();
        // SAFETY: the bytes are kept alive in the document.
        let h = unsafe {
            (api().FPDF_LoadMemDocument64)(
                bytes.as_ptr() as *const c_void,
                bytes.len(),
                if password.is_empty() { std::ptr::null() } else { pw.as_ptr() },
            )
        };
        if h.is_null() {
            // SAFETY: plain call.
            let err = unsafe { (api().FPDF_GetLastError)() };
            return Err(match err {
                ERR_PASSWORD => OpenError::Password,
                ERR_SECURITY => OpenError::Broken(
                    "This PDF uses an encryption method that is not supported.".into(),
                ),
                ERR_FORMAT | ERR_FILE => OpenError::Broken(
                    "This file is not a PDF, or it is too damaged to open.".into(),
                ),
                _ => OpenError::Broken("The PDF could not be opened.".into()),
            });
        }
        Ok(Document {
            h,
            _bytes: bytes,
            form: None,
            fonts: Default::default(),
        })
    }

    /// A new, empty document.
    pub fn new() -> Result<Document, String> {
        available()?;
        // SAFETY: plain call.
        let h = unsafe { (api().FPDF_CreateNewDocument)() };
        if h.is_null() {
            return Err("Could not create a document.".into());
        }
        Ok(Document {
            h,
            _bytes: Vec::new(),
            form: None,
            fonts: Default::default(),
        })
    }

    pub fn page_count(&self) -> usize {
        // SAFETY: valid handle.
        unsafe { (api().FPDF_GetPageCount)(self.h).max(0) as usize }
    }

    /// The displayed size of a page without loading it.
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        let mut s = FS_SIZEF::default();
        // SAFETY: valid handle and out pointer.
        let ok = unsafe { (api().FPDF_GetPageSizeByIndexF)(self.h, index as c_int, &mut s) };
        (ok != 0).then_some((s.width, s.height))
    }

    pub fn page(&self, index: usize) -> Result<Page<'_>, String> {
        if index >= self.page_count() {
            return Err(format!("There is no page {}.", index + 1));
        }
        // SAFETY: valid handle and index.
        let h = unsafe { (api().FPDF_LoadPage)(self.h, index as c_int) };
        if h.is_null() {
            return Err(format!("Page {} could not be read.", index + 1));
        }
        if let Some(f) = &self.form {
            // SAFETY: page and form of this document.
            unsafe { (api().FORM_OnAfterLoadPage)(h, f.h) };
        }
        Ok(Page {
            h,
            doc: self,
            index,
        })
    }

    /// Saves the whole document (a full rewrite, not an incremental update).
    /// `remove_security` drops the password and permissions.
    pub fn save(&self, remove_security: bool) -> Result<Vec<u8>, String> {
        let mut w = Writer {
            fw: FPDF_FILEWRITE {
                version: 1,
                WriteBlock: Some(write_block),
            },
            out: Vec::new(),
        };
        let flags = if remove_security {
            FPDF_REMOVE_SECURITY
        } else {
            FPDF_NO_INCREMENTAL
        };
        // SAFETY: `w` outlives the call; `write_block` casts back to Writer.
        let ok = unsafe { (api().FPDF_SaveAsCopy)(self.h, &mut w.fw, flags) };
        if ok == 0 || w.out.is_empty() {
            return Err("The PDF could not be saved.".into());
        }
        Ok(w.out)
    }

    /// The bytes the document was opened from (empty for a new document).
    pub fn source(&self) -> &[u8] {
        &self._bytes
    }

    /// The bytes it was opened from, exactly as they were, with the changes
    /// added at the end. Signatures made before stay valid for what they
    /// signed; a full rewrite would break them.
    pub fn save_added(&self) -> Result<Vec<u8>, String> {
        if self._bytes.is_empty() {
            return self.save(false);
        }
        let mut w = Writer { fw: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, out: Vec::new() };
        // SAFETY: as in `save`.
        let ok = unsafe { (api().FPDF_SaveAsCopy)(self.h, &mut w.fw, FPDF_INCREMENTAL) };
        if ok == 0 || !w.out.starts_with(&self._bytes) {
            return Err("The PDF could not be saved.".into());
        }
        Ok(w.out)
    }

    /// The permission bits (-1 / all set when there are no restrictions).
    pub fn permissions(&self) -> u32 {
        // SAFETY: valid handle.
        unsafe { (api().FPDF_GetDocPermissions)(self.h) }
    }

    /// The revision of the standard security handler, or -1 when not encrypted.
    pub fn security_revision(&self) -> i32 {
        // SAFETY: valid handle.
        unsafe { (api().FPDF_GetSecurityHandlerRevision)(self.h) }
    }

    pub fn is_encrypted(&self) -> bool {
        self.security_revision() >= 0
    }

    pub fn file_version(&self) -> Option<i32> {
        let mut v = 0;
        // SAFETY: valid handle and out pointer.
        let ok = unsafe { (api().FPDF_GetFileVersion)(self.h, &mut v) };
        (ok != 0).then_some(v)
    }

    /// An Info dictionary entry ("Title", "Author", "Producer", ...).
    pub fn meta(&self, tag: &str) -> String {
        let tag = CString::new(tag).unwrap_or_default();
        read_utf16(|buf, len| {
            // SAFETY: buffer of `len` bytes or null.
            unsafe { (api().FPDF_GetMetaText)(self.h, tag.as_ptr(), buf as *mut c_void, len) }
        })
    }

    pub fn page_label(&self, index: usize) -> String {
        read_utf16(|buf, len| {
            // SAFETY: buffer of `len` bytes or null.
            unsafe { (api().FPDF_GetPageLabel)(self.h, index as c_int, buf as *mut c_void, len) }
        })
    }

    fn dest_target(&self, dest: FPDF_DEST) -> Option<(usize, Option<f32>)> {
        if dest.is_null() {
            return None;
        }
        // SAFETY: valid handles and out pointers.
        unsafe {
            let page = (api().FPDFDest_GetDestPageIndex)(self.h, dest);
            if page < 0 {
                return None;
            }
            let (mut hx, mut hy, mut hz) = (0, 0, 0);
            let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
            let ok = (api().FPDFDest_GetLocationInPage)(dest, &mut hx, &mut hy, &mut hz, &mut x, &mut y, &mut z);
            Some((page as usize, (ok != 0 && hy != 0).then_some(y)))
        }
    }

    fn action_target(&self, action: FPDF_ACTION) -> Option<LinkTarget> {
        if action.is_null() {
            return None;
        }
        // SAFETY: valid handles.
        unsafe {
            match (api().FPDFAction_GetType)(action) {
                ACTION_GOTO => {
                    let dest = (api().FPDFAction_GetDest)(self.h, action);
                    self.dest_target(dest).map(|(p, y)| LinkTarget::Page(p, y))
                }
                ACTION_URI => {
                    let n = (api().FPDFAction_GetURIPath)(self.h, action, std::ptr::null_mut(), 0) as usize;
                    if n == 0 {
                        return None;
                    }
                    let mut buf = vec![0u8; n];
                    (api().FPDFAction_GetURIPath)(self.h, action, buf.as_mut_ptr() as *mut c_void, n as c_ulong);
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let uri = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                    (!uri.is_empty()).then_some(LinkTarget::Uri(uri))
                }
                _ => None,
            }
        }
    }

    /// The outline (bookmarks), at most `limit` entries in total.
    pub fn outline(&self, limit: usize) -> Vec<Outline> {
        let mut count = 0;
        let mut seen = std::collections::HashSet::new();
        self.outline_level(std::ptr::null_mut(), 0, limit, &mut count, &mut seen)
    }

    fn outline_level(
        &self,
        parent: FPDF_BOOKMARK,
        depth: usize,
        limit: usize,
        count: &mut usize,
        seen: &mut std::collections::HashSet<usize>,
    ) -> Vec<Outline> {
        let mut out = Vec::new();
        if depth > 32 {
            return out;
        }
        // SAFETY: valid handles; loops are cut by `seen` (outlines may be cyclic).
        unsafe {
            let mut b = (api().FPDFBookmark_GetFirstChild)(self.h, parent);
            while !b.is_null() && *count < limit {
                if !seen.insert(b as usize) {
                    break;
                }
                *count += 1;
                let title = read_utf16(|buf, len| (api().FPDFBookmark_GetTitle)(b, buf as *mut c_void, len));
                let mut target = self.dest_target((api().FPDFBookmark_GetDest)(self.h, b));
                if target.is_none() {
                    if let Some(LinkTarget::Page(p, y)) = self.action_target((api().FPDFBookmark_GetAction)(b)) {
                        target = Some((p, y));
                    }
                }
                let children = self.outline_level(b, depth + 1, limit, count, seen);
                out.push(Outline {
                    title: title.trim().to_string(),
                    page: target.map(|t| t.0),
                    y: target.and_then(|t| t.1),
                    children,
                });
                b = (api().FPDFBookmark_GetNextSibling)(self.h, b);
            }
        }
        out
    }

    /// Copies pages of `src` into this document before `at`.
    pub fn import_pages(&mut self, src: &Document, pages: &[usize], at: usize) -> Result<(), String> {
        let idx: Vec<c_int> = pages.iter().map(|&p| p as c_int).collect();
        // SAFETY: both documents valid; indices checked by PDFium.
        let ok = unsafe {
            (api().FPDF_ImportPagesByIndex)(self.h, src.h, idx.as_ptr(), idx.len() as c_ulong, at as c_int)
        };
        if ok == 0 {
            return Err("The pages could not be copied.".into());
        }
        Ok(())
    }

    /// Moves `pages` (in the given order) so that the first lands at `dest`
    /// (counted after the move).
    pub fn move_pages(&mut self, pages: &[usize], dest: usize) -> Result<(), String> {
        let idx: Vec<c_int> = pages.iter().map(|&p| p as c_int).collect();
        // SAFETY: valid handle; PDFium validates the indices.
        let ok = unsafe { (api().FPDF_MovePages)(self.h, idx.as_ptr(), idx.len() as c_ulong, dest as c_int) };
        if ok == 0 {
            return Err("The pages could not be moved.".into());
        }
        Ok(())
    }

    pub fn delete_page(&mut self, index: usize) {
        if index < self.page_count() {
            // SAFETY: valid handle and index.
            unsafe { (api().FPDFPage_Delete)(self.h, index as c_int) };
        }
    }

    /// Inserts an empty page of the given size (points).
    pub fn new_page(&mut self, at: usize, width: f32, height: f32) -> Result<(), String> {
        // SAFETY: valid handle.
        let h = unsafe { (api().FPDFPage_New)(self.h, at as c_int, width as f64, height as f64) };
        if h.is_null() {
            return Err("Could not add a page.".into());
        }
        // SAFETY: page just created.
        unsafe { (api().FPDF_ClosePage)(h) };
        Ok(())
    }

    /// Puts `nx` × `ny` pages on each sheet of the given size (n-up).
    pub fn n_up(&self, width: f32, height: f32, nx: usize, ny: usize) -> Result<Document, String> {
        // SAFETY: valid handle.
        let h = unsafe { (api().FPDF_ImportNPagesToOne)(self.h, width, height, nx, ny) };
        if h.is_null() {
            return Err("Could not arrange the pages.".into());
        }
        Ok(Document {
            h,
            _bytes: Vec::new(),
            form: None,
            fonts: Default::default(),
        })
    }

    /// AcroForm (1) or XFA (2, 3) forms; 0 when there is no form.
    pub fn form_type(&self) -> i32 {
        // SAFETY: valid handle.
        unsafe { (api().FPDF_GetFormType)(self.h) }
    }

    /// Starts the form-fill environment (for field values, filling and
    /// drawing fields). Pages loaded afterwards take part in it.
    pub fn init_forms(&mut self) {
        if self.form.is_some() {
            return;
        }
        let mut info = Box::new(FPDF_FORMFILLINFO {
            version: 1,
            Release: None,
            FFI_Invalidate: None,
            FFI_OutputSelectedRect: None,
            FFI_SetCursor: None,
            FFI_SetTimer: Some(set_timer),
            FFI_KillTimer: Some(kill_timer),
            FFI_GetLocalTime: Some(local_time),
            FFI_OnChange: None,
            FFI_GetPage: None,
            FFI_GetCurrentPage: None,
            FFI_GetRotation: None,
            FFI_ExecuteNamedAction: None,
            FFI_SetTextFieldFocus: None,
            FFI_DoURIAction: None,
            FFI_DoGoToAction: None,
            m_pJsPlatform: std::ptr::null_mut(),
            xfa_disabled: 1,
            rest: [None; 17],
        });
        // SAFETY: the info box lives as long as the environment.
        let h = unsafe { (api().FPDFDOC_InitFormFillEnvironment)(self.h, &mut *info) };
        if !h.is_null() {
            // SAFETY: valid form handle. Fields are tinted lightly so they can be found.
            unsafe {
                (api().FPDF_SetFormFieldHighlightColor)(h, 0, 0x00E8C8B0);
                (api().FPDF_SetFormFieldHighlightAlpha)(h, 70);
            }
            self.form = Some(Box::new(FormEnv { info, h }));
        }
    }

    pub fn has_forms_env(&self) -> bool {
        self.form.is_some()
    }

    fn form_handle(&self) -> FPDF_FORMHANDLE {
        self.form.as_ref().map(|f| f.h).unwrap_or(std::ptr::null_mut())
    }

    /// The signatures in the document.
    pub fn signatures(&self) -> Vec<SignatureInfo> {
        let mut out = Vec::new();
        // SAFETY: valid handles; buffers sized by a first call.
        unsafe {
            let n = (api().FPDF_GetSignatureCount)(self.h);
            for i in 0..n.max(0) {
                let s = (api().FPDF_GetSignatureObject)(self.h, i);
                if s.is_null() {
                    continue;
                }
                let mut info = SignatureInfo::default();
                let len = (api().FPDFSignatureObj_GetContents)(s, std::ptr::null_mut(), 0) as usize;
                info.contents = vec![0u8; len];
                if len > 0 {
                    (api().FPDFSignatureObj_GetContents)(s, info.contents.as_mut_ptr() as *mut c_void, len as c_ulong);
                }
                let len = (api().FPDFSignatureObj_GetByteRange)(s, std::ptr::null_mut(), 0) as usize;
                let mut br = vec![0 as c_int; len];
                if len > 0 {
                    (api().FPDFSignatureObj_GetByteRange)(s, br.as_mut_ptr(), len as c_ulong);
                }
                info.byte_range = br.into_iter().map(|v| v as i64).collect();
                let len = (api().FPDFSignatureObj_GetSubFilter)(s, std::ptr::null_mut(), 0) as usize;
                if len > 0 {
                    let mut b = vec![0u8; len];
                    (api().FPDFSignatureObj_GetSubFilter)(s, b.as_mut_ptr() as *mut _, len as c_ulong);
                    info.sub_filter = String::from_utf8_lossy(&b).trim_end_matches('\0').to_string();
                }
                info.reason = read_utf16(|buf, len| (api().FPDFSignatureObj_GetReason)(s, buf as *mut c_void, len));
                let len = (api().FPDFSignatureObj_GetTime)(s, std::ptr::null_mut(), 0) as usize;
                if len > 0 {
                    let mut b = vec![0u8; len];
                    (api().FPDFSignatureObj_GetTime)(s, b.as_mut_ptr() as *mut _, len as c_ulong);
                    info.time = String::from_utf8_lossy(&b).trim_end_matches('\0').to_string();
                }
                out.push(info);
            }
        }
        out
    }

    /// Loads a TrueType font (embedded whole) for new text. The same font
    /// file loaded again into this document reuses the first copy.
    pub fn load_font(&self, data: &[u8], cid: bool) -> Option<Font> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data.hash(&mut hasher);
        cid.hash(&mut hasher);
        let key = (data.len(), hasher.finish());
        if let Some(&(_, _, h)) = self.fonts.borrow().iter().find(|f| (f.0, f.1) == key) {
            return Some(Font { h, close: false });
        }
        // SAFETY: PDFium copies the font data.
        let h = unsafe { (api().FPDFText_LoadFont)(self.h, data.as_ptr(), data.len() as u32, FONT_TRUETYPE, cid as c_int) };
        if h.is_null() {
            return None;
        }
        self.fonts.borrow_mut().push((key.0, key.1, h));
        Some(Font { h, close: false })
    }

    /// One of the 14 standard fonts ("Helvetica", "Helvetica-Bold", ...).
    pub fn standard_font(&self, name: &str) -> Option<Font> {
        let n = CString::new(name).ok()?;
        // SAFETY: valid handle and name.
        let h = unsafe { (api().FPDFText_LoadStandardFont)(self.h, n.as_ptr()) };
        (!h.is_null()).then_some(Font { h, close: true })
    }

    /// A new image object holding a bitmap.
    pub fn new_image(&self, img: &Rgba) -> Result<PageObject, String> {
        // SAFETY: valid handle; the bitmap is copied into the object.
        unsafe {
            let obj = (api().FPDFPageObj_NewImageObj)(self.h);
            if obj.is_null() {
                return Err("Could not create an image.".into());
            }
            let bmp = Bitmap::from_rgba(img)?;
            let ok = (api().FPDFImageObj_SetBitmap)(std::ptr::null_mut(), 0, obj, bmp.h);
            if ok == 0 {
                (api().FPDFPageObj_Destroy)(obj);
                return Err("Could not store the image.".into());
            }
            Ok(PageObject { h: obj, owned: true })
        }
    }

    /// A new image object holding a JPEG file as it is (no re-encoding).
    pub fn new_jpeg_image(&self, jpeg: &[u8]) -> Result<PageObject, String> {
        unsafe extern "C" fn get_block(param: *mut c_void, pos: c_ulong, buf: *mut u8, size: c_ulong) -> c_int {
            // SAFETY: `param` points to the slice for the duration of the call below.
            let data = &*(param as *const &[u8]);
            let (pos, size) = (pos as usize, size as usize);
            if pos + size > data.len() {
                return 0;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr().add(pos), buf, size);
            1
        }
        let slice: &[u8] = jpeg;
        let mut access = FPDF_FILEACCESS {
            m_FileLen: jpeg.len() as c_ulong,
            m_GetBlock: Some(get_block),
            m_Param: &slice as *const &[u8] as *mut c_void,
        };
        // SAFETY: the data outlives the call; "inline" loads it right away.
        unsafe {
            let obj = (api().FPDFPageObj_NewImageObj)(self.h);
            if obj.is_null() {
                return Err("Could not create an image.".into());
            }
            let ok = (api().FPDFImageObj_LoadJpegFileInline)(std::ptr::null_mut(), 0, obj, &mut access);
            if ok == 0 {
                (api().FPDFPageObj_Destroy)(obj);
                return Err("Could not read the JPEG image.".into());
            }
            Ok(PageObject { h: obj, owned: true })
        }
    }

    /// A text object in a loaded font.
    pub fn new_text(&self, font: &Font, size: f32, text: &str) -> Result<PageObject, String> {
        // SAFETY: valid handles.
        unsafe {
            let obj = (api().FPDFPageObj_CreateTextObj)(self.h, font.h, size);
            if obj.is_null() {
                return Err("Could not create text.".into());
            }
            let w = wide(text);
            (api().FPDFText_SetText)(obj, w.as_ptr());
            Ok(PageObject { h: obj, owned: true })
        }
    }
}

/// A font that belongs to an existing text object (not closed by us).
pub struct FontRef {
    h: FPDF_FONT,
}

impl Document {
    /// A text object in the same font as an existing one.
    pub fn new_text_like(&self, font: &FontRef, size: f32, text: &str) -> Result<PageObject, String> {
        // SAFETY: valid handles.
        unsafe {
            let obj = (api().FPDFPageObj_CreateTextObj)(self.h, font.h, size);
            if obj.is_null() {
                return Err("Could not create text.".into());
            }
            let w = wide(text);
            (api().FPDFText_SetText)(obj, w.as_ptr());
            Ok(PageObject { h: obj, owned: true })
        }
    }
}

/// A font loaded into a document. Closing it does not remove it from pages
/// that use it.
pub struct Font {
    h: FPDF_FONT,
    /// False for fonts kept by the document (closed with it).
    close: bool,
}

impl Drop for Font {
    fn drop(&mut self) {
        if self.close {
            // SAFETY: font handle created once, closed once.
            unsafe { (api().FPDFFont_Close)(self.h) }
        }
    }
}

struct Bitmap {
    h: FPDF_BITMAP,
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: created by FPDFBitmap_CreateEx, destroyed once.
        unsafe { (api().FPDFBitmap_Destroy)(self.h) }
    }
}

impl Bitmap {
    fn new(w: u32, h: u32) -> Result<Bitmap, String> {
        if w == 0 || h == 0 || (w as u64) * (h as u64) > 400_000_000 {
            return Err("The image size is out of range.".into());
        }
        // SAFETY: PDFium allocates the buffer.
        let b = unsafe { (api().FPDFBitmap_CreateEx)(w as c_int, h as c_int, BITMAP_BGRA, std::ptr::null_mut(), 0) };
        if b.is_null() {
            return Err("Not enough memory for the image.".into());
        }
        Ok(Bitmap { h: b })
    }

    fn from_rgba(img: &Rgba) -> Result<Bitmap, String> {
        let b = Bitmap::new(img.width, img.height)?;
        // SAFETY: the buffer is height × stride bytes, BGRA.
        unsafe {
            let stride = (api().FPDFBitmap_GetStride)(b.h) as usize;
            let buf = (api().FPDFBitmap_GetBuffer)(b.h) as *mut u8;
            for y in 0..img.height as usize {
                let row = std::slice::from_raw_parts_mut(buf.add(y * stride), img.width as usize * 4);
                let src = &img.pixels[y * img.width as usize * 4..(y + 1) * img.width as usize * 4];
                for (d, s) in row.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
        }
        Ok(b)
    }

    /// The pixels as RGBA. `rgba_order`: the bitmap was rendered with
    /// FPDF_REVERSE_BYTE_ORDER (already RGBA).
    fn to_rgba(&self, rgba_order: bool) -> Rgba {
        // SAFETY: reading inside the bitmap's buffer.
        unsafe {
            let w = (api().FPDFBitmap_GetWidth)(self.h).max(0) as usize;
            let h = (api().FPDFBitmap_GetHeight)(self.h).max(0) as usize;
            let stride = (api().FPDFBitmap_GetStride)(self.h).max(0) as usize;
            let format = (api().FPDFBitmap_GetFormat)(self.h);
            let buf = (api().FPDFBitmap_GetBuffer)(self.h) as *const u8;
            let mut pixels = vec![0u8; w * h * 4];
            if buf.is_null() {
                return Rgba { width: w as u32, height: h as u32, pixels };
            }
            for y in 0..h {
                let dst = &mut pixels[y * w * 4..(y + 1) * w * 4];
                match format {
                    // Gray
                    1 => {
                        let row = std::slice::from_raw_parts(buf.add(y * stride), w);
                        for (d, &g) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                            d.copy_from_slice(&[g, g, g, 255]);
                        }
                    }
                    // BGR
                    2 => {
                        let row = std::slice::from_raw_parts(buf.add(y * stride), w * 3);
                        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<3>().0) {
                            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
                        }
                    }
                    _ => {
                        let row = std::slice::from_raw_parts(buf.add(y * stride), w * 4);
                        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<4>().0) {
                            let a = if format == BITMAP_BGRX { 255 } else { s[3] };
                            if rgba_order {
                                d.copy_from_slice(&[s[0], s[1], s[2], a]);
                            } else {
                                d.copy_from_slice(&[s[2], s[1], s[0], a]);
                            }
                        }
                    }
                }
            }
            Rgba { width: w as u32, height: h as u32, pixels }
        }
    }
}

/// How to render.
#[derive(Clone, Copy, Debug)]
pub struct RenderOpts {
    /// Draw annotations and form fields.
    pub annotations: bool,
    /// For printing (uses print appearance streams).
    pub printing: bool,
    pub grayscale: bool,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts {
            annotations: true,
            printing: false,
            grayscale: false,
        }
    }
}

/// A loaded page.
pub struct Page<'d> {
    pub(crate) h: FPDF_PAGE,
    doc: &'d Document,
    pub index: usize,
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        // SAFETY: page loaded once, closed once (after the form is told).
        unsafe {
            if let Some(f) = &self.doc.form {
                (api().FORM_OnBeforeClosePage)(self.h, f.h);
            }
            (api().FPDF_ClosePage)(self.h)
        }
    }
}

/// A page object (text, path, image, form XObject). Objects created but not
/// yet inserted are destroyed when dropped.
pub struct PageObject {
    pub(crate) h: FPDF_PAGEOBJECT,
    owned: bool,
}

impl Drop for PageObject {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: an object never handed to a page.
            unsafe { (api().FPDFPageObj_Destroy)(self.h) }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjKind {
    Text,
    Path,
    Image,
    Shading,
    Form,
    Other,
}

impl PageObject {
    /// A non-owning handle to an object that belongs to a page or form.
    pub(crate) fn borrowed(h: FPDF_PAGEOBJECT) -> PageObject {
        PageObject { h, owned: false }
    }

    pub fn kind(&self) -> ObjKind {
        // SAFETY: valid object.
        match unsafe { (api().FPDFPageObj_GetType)(self.h) } {
            OBJ_TEXT => ObjKind::Text,
            OBJ_PATH => ObjKind::Path,
            OBJ_IMAGE => ObjKind::Image,
            OBJ_SHADING => ObjKind::Shading,
            OBJ_FORM => ObjKind::Form,
            _ => ObjKind::Other,
        }
    }

    pub fn bounds(&self) -> Option<PdfRect> {
        let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
        // SAFETY: valid object and out pointers.
        let ok = unsafe { (api().FPDFPageObj_GetBounds)(self.h, &mut l, &mut b, &mut r, &mut t) };
        (ok != 0).then(|| PdfRect::new(l, b, r, t))
    }

    pub fn matrix(&self) -> Option<[f32; 6]> {
        let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
        // SAFETY: valid object.
        let ok = unsafe { (api().FPDFPageObj_GetMatrix)(self.h, &mut m) };
        (ok != 0).then_some([m.a, m.b, m.c, m.d, m.e, m.f])
    }

    pub fn set_matrix(&mut self, m: [f32; 6]) {
        let m = FS_MATRIX { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4], f: m[5] };
        // SAFETY: valid object.
        unsafe { (api().FPDFPageObj_SetMatrix)(self.h, &m) };
    }

    /// Multiplies the object's matrix by `m` (applied after it).
    pub fn transform(&mut self, m: [f64; 6]) {
        // SAFETY: valid object.
        unsafe { (api().FPDFPageObj_Transform)(self.h, m[0], m[1], m[2], m[3], m[4], m[5]) }
    }

    pub fn set_fill(&mut self, rgba: [u8; 4]) {
        // SAFETY: valid object.
        unsafe { (api().FPDFPageObj_SetFillColor)(self.h, rgba[0] as u32, rgba[1] as u32, rgba[2] as u32, rgba[3] as u32) };
    }

    pub fn fill(&self) -> Option<[u8; 4]> {
        let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
        // SAFETY: valid object.
        let ok = unsafe { (api().FPDFPageObj_GetFillColor)(self.h, &mut r, &mut g, &mut b, &mut a) };
        (ok != 0).then_some([r as u8, g as u8, b as u8, a as u8])
    }

    /// The font of a text object (owned by the document).
    pub fn font_handle(&self) -> Option<FontRef> {
        // SAFETY: valid text object.
        let h = unsafe { (api().FPDFTextObj_GetFont)(self.h) };
        (!h.is_null()).then_some(FontRef { h })
    }

    pub fn set_stroke(&mut self, rgba: [u8; 4], width: f32) {
        // SAFETY: valid object.
        unsafe {
            (api().FPDFPageObj_SetStrokeColor)(self.h, rgba[0] as u32, rgba[1] as u32, rgba[2] as u32, rgba[3] as u32);
            (api().FPDFPageObj_SetStrokeWidth)(self.h, width);
            (api().FPDFPageObj_SetLineJoin)(self.h, 1);
            (api().FPDFPageObj_SetLineCap)(self.h, 1);
        }
    }

    pub fn set_text_render_mode(&mut self, mode: i32) {
        // SAFETY: valid text object.
        unsafe { (api().FPDFTextObj_SetTextRenderMode)(self.h, mode) };
    }

    pub fn text_render_mode(&self) -> i32 {
        // SAFETY: valid text object.
        unsafe { (api().FPDFTextObj_GetTextRenderMode)(self.h) }
    }

    pub fn font_size(&self) -> f32 {
        let mut s = 0f32;
        // SAFETY: valid text object.
        unsafe { (api().FPDFTextObj_GetFontSize)(self.h, &mut s) };
        s
    }

    /// The text of a text object (needs the page's text layer).
    pub fn text(&self, tp: &TextPage) -> String {
        read_utf16(|buf, len| {
            // SAFETY: buffer of `len` bytes or null.
            unsafe { (api().FPDFTextObj_GetText)(self.h, tp.h, buf, len) }
        })
    }

    /// A new path starting at (x, y).
    pub fn new_path(x: f32, y: f32) -> Result<PageObject, String> {
        available()?;
        // SAFETY: plain call.
        let h = unsafe { (api().FPDFPageObj_CreateNewPath)(x, y) };
        if h.is_null() {
            return Err("Could not create a shape.".into());
        }
        Ok(PageObject { h, owned: true })
    }

    pub fn new_rect(r: PdfRect) -> Result<PageObject, String> {
        available()?;
        // SAFETY: plain call.
        let h = unsafe { (api().FPDFPageObj_CreateNewRect)(r.left, r.bottom, r.width(), r.height()) };
        if h.is_null() {
            return Err("Could not create a shape.".into());
        }
        Ok(PageObject { h, owned: true })
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        // SAFETY: valid path.
        unsafe { (api().FPDFPath_MoveTo)(self.h, x, y) };
    }
    pub fn line_to(&mut self, x: f32, y: f32) {
        // SAFETY: valid path.
        unsafe { (api().FPDFPath_LineTo)(self.h, x, y) };
    }
    pub fn bezier_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32) {
        // SAFETY: valid path.
        unsafe { (api().FPDFPath_BezierTo)(self.h, x1, y1, x2, y2, x3, y3) };
    }
    pub fn close_path(&mut self) {
        // SAFETY: valid path.
        unsafe { (api().FPDFPath_Close)(self.h) };
    }
    /// `fill`: 0 none, 1 even-odd, 2 non-zero winding.
    pub fn set_draw_mode(&mut self, fill: i32, stroke: bool) {
        // SAFETY: valid path.
        unsafe { (api().FPDFPath_SetDrawMode)(self.h, fill, stroke as c_int) };
    }

    pub fn image_pixel_size(&self) -> Option<(u32, u32)> {
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: valid image object.
        let ok = unsafe { (api().FPDFImageObj_GetImagePixelSize)(self.h, &mut w, &mut h) };
        (ok != 0 && w > 0 && h > 0).then_some((w, h))
    }

    /// The decoded pixels of an image object (without its mask).
    pub fn image_pixels(&self) -> Option<Rgba> {
        // SAFETY: valid image object; the returned bitmap is ours to destroy.
        unsafe {
            let b = (api().FPDFImageObj_GetBitmap)(self.h);
            if b.is_null() {
                return None;
            }
            let bmp = Bitmap { h: b };
            Some(bmp.to_rgba(false))
        }
    }

    /// The pixels of an image object with its transparency (soft mask,
    /// stencil mask or colour key) as alpha, one pixel per image sample.
    /// `None` when PDFium cannot produce them at the image's own size.
    pub fn image_pixels_with_alpha(&mut self, doc: &Document, page: &Page<'_>) -> Option<Rgba> {
        let (w, h) = self.image_pixel_size()?;
        let m = self.matrix()?;
        // Rendered at exactly one device pixel per sample.
        self.set_matrix([w as f32, 0.0, 0.0, h as f32, 0.0, 0.0]);
        // SAFETY: valid document, page and image object; the bitmap is ours.
        let out = unsafe {
            let b = (api().FPDFImageObj_GetRenderedBitmap)(doc.h, page.h, self.h);
            if b.is_null() {
                None
            } else {
                let bmp = Bitmap { h: b };
                Some(bmp.to_rgba(false))
            }
        };
        self.set_matrix(m);
        out.filter(|img| img.width == w && img.height == h)
    }

    /// Replaces the pixels of an image object.
    pub fn set_image_pixels(&mut self, img: &Rgba) -> Result<(), String> {
        let bmp = Bitmap::from_rgba(img)?;
        // SAFETY: valid image object and bitmap.
        let ok = unsafe { (api().FPDFImageObj_SetBitmap)(std::ptr::null_mut(), 0, self.h, bmp.h) };
        if ok == 0 {
            return Err("Could not replace the image.".into());
        }
        Ok(())
    }

    /// Children of a form XObject.
    pub fn form_children(&self) -> Vec<PageObject> {
        // SAFETY: valid form object; children are owned by it.
        unsafe {
            let n = (api().FPDFFormObj_CountObjects)(self.h).max(0);
            (0..n)
                .map(|i| (api().FPDFFormObj_GetObject)(self.h, i as c_ulong))
                .filter(|h| !h.is_null())
                .map(|h| PageObject { h, owned: false })
                .collect()
        }
    }

    /// Removes (and frees) a child of a form XObject.
    pub fn form_remove(&mut self, child: PageObject) -> bool {
        // SAFETY: the child belongs to this form; after removal it is ours.
        unsafe {
            let ok = (api().FPDFFormObj_RemoveObject)(self.h, child.h) != 0;
            if ok {
                (api().FPDFPageObj_Destroy)(child.h);
            }
            std::mem::forget(child);
            ok
        }
    }

    /// Takes a child out of a form XObject; the caller owns it afterwards
    /// (to insert it elsewhere).
    pub fn form_take(&mut self, child: PageObject) -> Option<PageObject> {
        // SAFETY: the child belongs to this form; after removal it is ours.
        unsafe {
            let ok = (api().FPDFFormObj_RemoveObject)(self.h, child.h) != 0;
            let h = child.h;
            std::mem::forget(child);
            ok.then_some(PageObject { h, owned: true })
        }
    }

    /// Applies `m` to the object's clipping path (see [`PageObject::transform`]).
    pub fn transform_clip(&mut self, m: [f64; 6]) {
        // SAFETY: valid object.
        unsafe { (api().FPDFPageObj_TransformClipPath)(self.h, m[0], m[1], m[2], m[3], m[4], m[5]) }
    }

    /// The marked-content id of the object (-1: none).
    pub fn marked_content_id(&self) -> i32 {
        // SAFETY: valid object.
        unsafe { (api().FPDFPageObj_GetMarkedContentID)(self.h) }
    }

    /// Text-valued properties `key` of the object's marked-content tags
    /// (for example `ActualText` or `Alt`).
    pub fn mark_strings(&self, key: &str) -> Vec<String> {
        let Ok(k) = CString::new(key) else { return Vec::new() };
        let mut out = Vec::new();
        // SAFETY: valid object; marks are owned by it; buffers sized as reported.
        unsafe {
            let n = (api().FPDFPageObj_CountMarks)(self.h).max(0);
            for i in 0..n {
                let m = (api().FPDFPageObj_GetMark)(self.h, i as c_ulong);
                if m.is_null() {
                    continue;
                }
                let mut need: c_ulong = 0;
                if (api().FPDFPageObjMark_GetParamStringValue)(m, k.as_ptr(), std::ptr::null_mut(), 0, &mut need) == 0 || need < 2 {
                    continue;
                }
                let mut buf = vec![0u16; need as usize / 2 + 1];
                let mut got: c_ulong = 0;
                if (api().FPDFPageObjMark_GetParamStringValue)(m, k.as_ptr(), buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as c_ulong, &mut got) != 0 {
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    out.push(String::from_utf16_lossy(&buf[..end]));
                }
            }
        }
        out
    }

    /// Removes property `key` from the object's marked-content tags where
    /// its text is one of `values` (the whole tag when the property cannot
    /// be removed on its own). Returns how many were removed.
    pub fn remove_mark_strings(&mut self, key: &str, values: &std::collections::HashSet<String>) -> usize {
        let Ok(k) = CString::new(key) else { return 0 };
        let mut removed = 0;
        // SAFETY: valid object; marks are owned by it.
        unsafe {
            let mut i = (api().FPDFPageObj_CountMarks)(self.h).max(0);
            while i > 0 {
                i -= 1;
                let m = (api().FPDFPageObj_GetMark)(self.h, i as c_ulong);
                if m.is_null() {
                    continue;
                }
                let mut need: c_ulong = 0;
                if (api().FPDFPageObjMark_GetParamStringValue)(m, k.as_ptr(), std::ptr::null_mut(), 0, &mut need) == 0 || need < 2 {
                    continue;
                }
                let mut buf = vec![0u16; need as usize / 2 + 1];
                let mut got: c_ulong = 0;
                if (api().FPDFPageObjMark_GetParamStringValue)(m, k.as_ptr(), buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as c_ulong, &mut got) == 0 {
                    continue;
                }
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                if !values.contains(&String::from_utf16_lossy(&buf[..end])) {
                    continue;
                }
                if (api().FPDFPageObjMark_RemoveParam)(self.h, m, k.as_ptr()) == 0 {
                    (api().FPDFPageObj_RemoveMark)(self.h, m);
                }
                removed += 1;
            }
        }
        removed
    }

    pub fn same(&self, other: &PageObject) -> bool {
        self.h == other.h
    }

    /// The segments of a path object, in the path's own space (apply
    /// [`PageObject::matrix`] for page space).
    pub fn path_segments(&self) -> Vec<PathSeg> {
        // SAFETY: valid path object; segments are owned by it.
        unsafe {
            let n = (api().FPDFPath_CountSegments)(self.h).max(0);
            (0..n).filter_map(|i| seg_of((api().FPDFPath_GetPathSegment)(self.h, i))).collect()
        }
    }

    /// Fill mode (see `ffi::FILL_*`) and whether the path is stroked.
    pub fn draw_mode(&self) -> (i32, bool) {
        let (mut f, mut s) = (0 as c_int, 0 as c_int);
        // SAFETY: valid path object.
        unsafe { (api().FPDFPath_GetDrawMode)(self.h, &mut f, &mut s) };
        (f, s != 0)
    }

    pub fn stroke(&self) -> Option<([u8; 4], f32)> {
        let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
        let mut w = 0f32;
        // SAFETY: valid object.
        unsafe {
            if (api().FPDFPageObj_GetStrokeColor)(self.h, &mut r, &mut g, &mut b, &mut a) == 0 {
                return None;
            }
            (api().FPDFPageObj_GetStrokeWidth)(self.h, &mut w);
        }
        Some(([r as u8, g as u8, b as u8, a as u8], w))
    }

    /// Line join and cap (PDF values).
    pub fn line_style(&self) -> (i32, i32) {
        // SAFETY: valid object.
        unsafe { ((api().FPDFPageObj_GetLineJoin)(self.h), (api().FPDFPageObj_GetLineCap)(self.h)) }
    }

    /// Sets stroke colour, width, join and cap exactly.
    pub fn set_stroke_style(&mut self, rgba: [u8; 4], width: f32, join: i32, cap: i32) {
        // SAFETY: valid object.
        unsafe {
            (api().FPDFPageObj_SetStrokeColor)(self.h, rgba[0] as u32, rgba[1] as u32, rgba[2] as u32, rgba[3] as u32);
            (api().FPDFPageObj_SetStrokeWidth)(self.h, width);
            (api().FPDFPageObj_SetLineJoin)(self.h, join.max(0));
            (api().FPDFPageObj_SetLineCap)(self.h, cap.max(0));
        }
    }

    /// The dash pattern and phase (empty: solid).
    pub fn dash(&self) -> (Vec<f32>, f32) {
        // SAFETY: valid object; the buffer holds `n` values.
        unsafe {
            let n = (api().FPDFPageObj_GetDashCount)(self.h).max(0) as usize;
            let mut v = vec![0f32; n];
            let mut phase = 0f32;
            if n > 0 && (api().FPDFPageObj_GetDashArray)(self.h, v.as_mut_ptr(), n) == 0 {
                v.clear();
            }
            (api().FPDFPageObj_GetDashPhase)(self.h, &mut phase);
            (v, phase)
        }
    }

    pub fn set_dash(&mut self, dash: &[f32], phase: f32) {
        if dash.is_empty() {
            return;
        }
        // SAFETY: valid object; `dash` outlives the call.
        unsafe { (api().FPDFPageObj_SetDashArray)(self.h, dash.as_ptr(), dash.len(), phase) };
    }

    /// The clipping paths that apply to the object, in page space.
    /// `None`: the clip could not be read.
    pub fn clip_paths(&self) -> Option<Vec<Vec<PathSeg>>> {
        // SAFETY: valid object; the clip path is owned by it.
        unsafe {
            let c = (api().FPDFPageObj_GetClipPath)(self.h);
            if c.is_null() {
                return Some(Vec::new());
            }
            // -1: the object has no clip.
            let n = (api().FPDFClipPath_CountPaths)(c);
            if n < 0 {
                return Some(Vec::new());
            }
            let mut out = Vec::new();
            for p in 0..n {
                let k = (api().FPDFClipPath_CountPathSegments)(c, p);
                if k < 0 {
                    return None;
                }
                let segs: Vec<PathSeg> = (0..k).filter_map(|i| seg_of((api().FPDFClipPath_GetPathSegment)(c, p, i))).collect();
                if segs.len() != k as usize {
                    return None;
                }
                out.push(segs);
            }
            Some(out)
        }
    }
}

/// One point of a path: `kind` is `ffi::SEGMENT_*`; a Bézier curve is three
/// consecutive `SEGMENT_BEZIERTO` points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathSeg {
    pub kind: i32,
    pub x: f32,
    pub y: f32,
    pub close: bool,
}

/// SAFETY: `s` is null or a valid segment.
unsafe fn seg_of(s: FPDF_PATHSEGMENT) -> Option<PathSeg> {
    if s.is_null() {
        return None;
    }
    let (mut x, mut y) = (0f32, 0f32);
    if (api().FPDFPathSegment_GetPoint)(s, &mut x, &mut y) == 0 {
        return None;
    }
    Some(PathSeg {
        kind: (api().FPDFPathSegment_GetType)(s),
        x,
        y,
        close: (api().FPDFPathSegment_GetClose)(s) != 0,
    })
}

/// A rendered region of a page.
pub struct RenderRequest {
    /// Pixels per point.
    pub scale: f32,
    /// The region of the scaled page to produce, in pixels: x, y, w, h.
    pub region: Option<[i32; 4]>,
    pub opts: RenderOpts,
}

impl<'d> Page<'d> {
    pub fn doc(&self) -> &'d Document {
        self.doc
    }

    pub fn width(&self) -> f32 {
        // SAFETY: valid page.
        unsafe { (api().FPDF_GetPageWidthF)(self.h) }
    }

    pub fn height(&self) -> f32 {
        // SAFETY: valid page.
        unsafe { (api().FPDF_GetPageHeightF)(self.h) }
    }

    pub fn rotation(&self) -> u8 {
        // SAFETY: valid page.
        (unsafe { (api().FPDFPage_GetRotation)(self.h) }).rem_euclid(4) as u8
    }

    pub fn set_rotation(&mut self, quarter_turns: u8) {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_SetRotation)(self.h, (quarter_turns % 4) as c_int) }
    }

    pub fn media_box(&self) -> Option<PdfRect> {
        let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
        // SAFETY: valid page.
        let ok = unsafe { (api().FPDFPage_GetMediaBox)(self.h, &mut l, &mut b, &mut r, &mut t) };
        (ok != 0).then(|| PdfRect::new(l, b, r, t))
    }

    pub fn crop_box(&self) -> Option<PdfRect> {
        let (mut l, mut b, mut r, mut t) = (0f32, 0f32, 0f32, 0f32);
        // SAFETY: valid page.
        let ok = unsafe { (api().FPDFPage_GetCropBox)(self.h, &mut l, &mut b, &mut r, &mut t) };
        (ok != 0).then(|| PdfRect::new(l, b, r, t))
    }

    pub fn set_crop_box(&mut self, r: PdfRect) {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_SetCropBox)(self.h, r.left, r.bottom, r.right, r.top) }
    }

    pub fn set_media_box(&mut self, r: PdfRect) {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_SetMediaBox)(self.h, r.left, r.bottom, r.right, r.top) }
    }

    /// The visible area: crop box within the media box.
    pub fn bbox(&self) -> PdfRect {
        let mut r = FS_RECTF::default();
        // SAFETY: valid page.
        let ok = unsafe { (api().FPDF_GetPageBoundingBox)(self.h, &mut r) };
        if ok != 0 {
            PdfRect::from_fs(r)
        } else {
            PdfRect::new(0.0, 0.0, self.width(), self.height())
        }
    }

    pub fn geom(&self) -> PageGeom {
        PageGeom {
            width: self.width(),
            height: self.height(),
            rotation: self.rotation(),
            bbox: self.bbox(),
        }
    }

    /// Renders the page (or a region of it) to RGBA on white.
    pub fn render(&self, req: &RenderRequest) -> Result<Rgba, String> {
        let full_w = (self.width() * req.scale).round().max(1.0) as i32;
        let full_h = (self.height() * req.scale).round().max(1.0) as i32;
        let [rx, ry, rw, rh] = req.region.unwrap_or([0, 0, full_w, full_h]);
        let (rw, rh) = (rw.max(1), rh.max(1));
        let bmp = Bitmap::new(rw as u32, rh as u32)?;
        let mut flags = FPDF_REVERSE_BYTE_ORDER | FPDF_LCD_TEXT;
        if req.opts.annotations {
            flags |= FPDF_ANNOT;
        }
        if req.opts.printing {
            flags = (flags & !FPDF_LCD_TEXT) | FPDF_PRINTING;
        }
        if req.opts.grayscale {
            flags |= FPDF_GRAYSCALE;
        }
        // SAFETY: valid page and bitmap; offsets place the region.
        unsafe {
            (api().FPDFBitmap_FillRect)(bmp.h, 0, 0, rw, rh, 0xFFFFFFFF);
            (api().FPDF_RenderPageBitmap)(bmp.h, self.h, -rx, -ry, full_w, full_h, 0, flags);
            if req.opts.annotations {
                if let Some(f) = &self.doc.form {
                    (api().FPDF_FFLDraw)(f.h, bmp.h, self.h, -rx, -ry, full_w, full_h, 0, flags);
                }
            }
        }
        let mut img = bmp.to_rgba(true);
        for p in img.pixels.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(img)
    }

    pub fn text(&self) -> Result<TextPage<'_>, String> {
        // SAFETY: valid page.
        let h = unsafe { (api().FPDFText_LoadPage)(self.h) };
        if h.is_null() {
            return Err("The text of this page could not be read.".into());
        }
        Ok(TextPage { h, _page: std::marker::PhantomData })
    }

    pub fn object_count(&self) -> usize {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_CountObjects)(self.h).max(0) as usize }
    }

    /// The page's objects (borrowed; they stay owned by the page).
    pub fn objects(&self) -> Vec<PageObject> {
        // SAFETY: valid page; objects belong to it.
        unsafe {
            (0..self.object_count())
                .map(|i| (api().FPDFPage_GetObject)(self.h, i as c_int))
                .filter(|h| !h.is_null())
                .map(|h| PageObject { h, owned: false })
                .collect()
        }
    }

    /// Adds an object on top of the page content.
    pub fn insert(&mut self, mut obj: PageObject) {
        // SAFETY: the page takes ownership.
        unsafe { (api().FPDFPage_InsertObject)(self.h, obj.h) };
        obj.owned = false;
    }

    /// Adds an object at a position in the drawing order (and reading order).
    pub fn insert_at(&mut self, mut obj: PageObject, index: usize) {
        // SAFETY: the page takes ownership when it succeeds.
        let ok = unsafe { (api().FPDFPage_InsertObjectAtIndex)(self.h, obj.h, index) } != 0;
        if ok {
            obj.owned = false;
        } else {
            self.insert(obj);
        }
    }

    /// Removes (and frees) an object of this page.
    pub fn remove(&mut self, obj: PageObject) -> bool {
        // SAFETY: the object belongs to this page; after removal it is ours.
        unsafe {
            let ok = (api().FPDFPage_RemoveObject)(self.h, obj.h) != 0;
            if ok {
                (api().FPDFPageObj_Destroy)(obj.h);
            }
            std::mem::forget(obj);
            ok
        }
    }

    /// Writes the changed objects back into the page's content stream.
    pub fn generate_content(&mut self) -> Result<(), String> {
        // SAFETY: valid page.
        let ok = unsafe { (api().FPDFPage_GenerateContent)(self.h) };
        if ok == 0 {
            return Err("The page content could not be updated.".into());
        }
        Ok(())
    }

    /// Merges annotations and form fields into the page content.
    /// `for_print`: use the print appearance.
    pub fn flatten(&mut self, for_print: bool) -> Result<bool, String> {
        // SAFETY: valid page.
        let r = unsafe { (api().FPDFPage_Flatten)(self.h, for_print as c_int) };
        match r {
            0 => Err("The page could not be flattened.".into()),
            1 => Ok(true),
            _ => Ok(false),
        }
    }

    /// Scales and moves the whole page content (`matrix`) and clips it.
    pub fn transform_with_clip(&mut self, m: [f32; 6], clip: Option<PdfRect>) -> bool {
        let mm = FS_MATRIX { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4], f: m[5] };
        let c = clip.map(|r| r.to_fs());
        // SAFETY: valid page.
        unsafe {
            (api().FPDFPage_TransFormWithClip)(
                self.h,
                &mm,
                c.as_ref().map(|r| r as *const FS_RECTF).unwrap_or(std::ptr::null()),
            ) != 0
        }
    }

    /// Links on the page (link annotations).
    pub fn links(&self) -> Vec<Link> {
        let mut out = Vec::new();
        // SAFETY: valid page; annotations closed after use.
        unsafe {
            let n = (api().FPDFPage_GetAnnotCount)(self.h);
            for i in 0..n.max(0) {
                let a = (api().FPDFPage_GetAnnot)(self.h, i);
                if a.is_null() {
                    continue;
                }
                if (api().FPDFAnnot_GetSubtype)(a) == ANNOT_LINK {
                    let link = (api().FPDFAnnot_GetLink)(a);
                    let mut r = FS_RECTF::default();
                    if !link.is_null() && (api().FPDFLink_GetAnnotRect)(link, &mut r) != 0 {
                        let target = self
                            .doc
                            .dest_target((api().FPDFLink_GetDest)(self.doc.h, link))
                            .map(|(p, y)| LinkTarget::Page(p, y))
                            .or_else(|| self.doc.action_target((api().FPDFLink_GetAction)(link)));
                        if let Some(target) = target {
                            out.push(Link { rect: PdfRect::from_fs(r), target });
                        }
                    }
                }
                (api().FPDFPage_CloseAnnot)(a);
            }
        }
        out
    }

    pub fn annot_count(&self) -> usize {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_GetAnnotCount)(self.h).max(0) as usize }
    }

    pub fn annot(&self, index: usize) -> Option<Annot> {
        // SAFETY: valid page.
        let h = unsafe { (api().FPDFPage_GetAnnot)(self.h, index as c_int) };
        (!h.is_null()).then_some(Annot { h })
    }

    pub fn remove_annot(&mut self, index: usize) -> bool {
        // SAFETY: valid page.
        unsafe { (api().FPDFPage_RemoveAnnot)(self.h, index as c_int) != 0 }
    }

    /// Creates an annotation of the given subtype (see `ffi::ANNOT_*`).
    pub fn create_annot(&mut self, subtype: i32) -> Result<Annot, String> {
        // SAFETY: valid page.
        let h = unsafe { (api().FPDFPage_CreateAnnot)(self.h, subtype) };
        if h.is_null() {
            return Err("Could not add the annotation.".into());
        }
        Ok(Annot { h })
    }

    // ---- Forms ---------------------------------------------------------------

    /// The form fields (widgets) on this page. Needs `init_forms`.
    pub fn fields(&self) -> Vec<Field> {
        let form = self.doc.form_handle();
        let mut out = Vec::new();
        if form.is_null() {
            return out;
        }
        for i in 0..self.annot_count() {
            let Some(a) = self.annot(i) else { continue };
            if a.subtype() != ANNOT_WIDGET {
                continue;
            }
            // SAFETY: valid form and annotation.
            unsafe {
                let kind = match (api().FPDFAnnot_GetFormFieldType)(form, a.h) {
                    FIELD_TEXTFIELD => FieldKind::Text,
                    FIELD_CHECKBOX => FieldKind::CheckBox,
                    FIELD_RADIOBUTTON => FieldKind::Radio,
                    FIELD_COMBOBOX => FieldKind::ComboBox,
                    FIELD_LISTBOX => FieldKind::ListBox,
                    FIELD_PUSHBUTTON => FieldKind::Button,
                    FIELD_SIGNATURE => FieldKind::Signature,
                    _ => FieldKind::Unknown,
                };
                let flags = (api().FPDFAnnot_GetFormFieldFlags)(form, a.h);
                let name = read_utf16(|b, l| (api().FPDFAnnot_GetFormFieldName)(form, a.h, b, l));
                let tooltip = read_utf16(|b, l| (api().FPDFAnnot_GetFormFieldAlternateName)(form, a.h, b, l));
                let value = read_utf16(|b, l| (api().FPDFAnnot_GetFormFieldValue)(form, a.h, b, l));
                let export_value = read_utf16(|b, l| (api().FPDFAnnot_GetFormFieldExportValue)(form, a.h, b, l));
                let checked = (api().FPDFAnnot_IsChecked)(form, a.h) != 0;
                let mut options = Vec::new();
                let mut selected = Vec::new();
                if matches!(kind, FieldKind::ComboBox | FieldKind::ListBox) {
                    let n = (api().FPDFAnnot_GetOptionCount)(form, a.h);
                    for k in 0..n.max(0) {
                        options.push(read_utf16(|b, l| (api().FPDFAnnot_GetOptionLabel)(form, a.h, k, b, l)));
                        if (api().FPDFAnnot_IsOptionSelected)(form, a.h, k) != 0 {
                            selected.push(k as usize);
                        }
                    }
                }
                out.push(Field {
                    page: self.index,
                    annot: i,
                    kind,
                    name,
                    tooltip,
                    value,
                    checked,
                    options,
                    selected,
                    read_only: flags & 1 != 0,
                    multiline: kind == FieldKind::Text && flags & (1 << 12) != 0,
                    rect: a.rect().unwrap_or_default(),
                    export_value,
                });
            }
        }
        out
    }

    /// Types `text` into a text field or editable combo box (replacing its value).
    pub fn set_field_text(&mut self, annot: usize, text: &str) -> Result<(), String> {
        let form = self.doc.form_handle();
        let a = self.annot(annot).ok_or("The field is gone.")?;
        if form.is_null() {
            return Err("Forms are not ready.".into());
        }
        let w = wide(text);
        // SAFETY: valid handles; focus is released afterwards so the value is committed.
        unsafe {
            if (api().FORM_SetFocusedAnnot)(form, a.h) == 0 {
                return Err("The field cannot be edited.".into());
            }
            (api().FORM_SelectAllText)(form, self.h);
            (api().FORM_ReplaceSelection)(form, self.h, w.as_ptr());
            (api().FORM_ForceToKillFocus)(form);
        }
        Ok(())
    }

    /// Clicks a check box or radio button.
    pub fn click_field(&mut self, annot: usize) -> Result<(), String> {
        let form = self.doc.form_handle();
        let a = self.annot(annot).ok_or("The field is gone.")?;
        let r = a.rect().ok_or("The field has no area.")?;
        let (x, y) = ((r.left + r.right) as f64 / 2.0, (r.bottom + r.top) as f64 / 2.0);
        // SAFETY: valid handles.
        unsafe {
            (api().FORM_OnLButtonDown)(form, self.h, 0, x, y);
            (api().FORM_OnLButtonUp)(form, self.h, 0, x, y);
            (api().FORM_ForceToKillFocus)(form);
        }
        Ok(())
    }

    /// Selects one option of a combo box or list box.
    pub fn select_option(&mut self, annot: usize, index: usize) -> Result<(), String> {
        let form = self.doc.form_handle();
        let a = self.annot(annot).ok_or("The field is gone.")?;
        // SAFETY: valid handles.
        unsafe {
            if (api().FORM_SetFocusedAnnot)(form, a.h) == 0 {
                return Err("The field cannot be edited.".into());
            }
            let ok = (api().FORM_SetIndexSelected)(form, self.h, index as c_int, 1);
            (api().FORM_ForceToKillFocus)(form);
            if ok == 0 {
                return Err("The option could not be chosen.".into());
            }
        }
        Ok(())
    }
}

/// An annotation handle (closed on drop).
pub struct Annot {
    pub(crate) h: FPDF_ANNOTATION,
}

impl Drop for Annot {
    fn drop(&mut self) {
        // SAFETY: handle from GetAnnot/CreateAnnot, closed once.
        unsafe { (api().FPDFPage_CloseAnnot)(self.h) }
    }
}

impl Annot {
    pub fn subtype(&self) -> i32 {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_GetSubtype)(self.h) }
    }

    pub fn rect(&self) -> Option<PdfRect> {
        let mut r = FS_RECTF::default();
        // SAFETY: valid annotation.
        let ok = unsafe { (api().FPDFAnnot_GetRect)(self.h, &mut r) };
        (ok != 0).then(|| PdfRect::from_fs(r))
    }

    pub fn set_rect(&mut self, r: PdfRect) {
        let fs = r.to_fs();
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetRect)(self.h, &fs) };
    }

    pub fn set_color(&mut self, rgba: [u8; 4]) -> bool {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetColor)(self.h, COLOR, rgba[0] as u32, rgba[1] as u32, rgba[2] as u32, rgba[3] as u32) != 0 }
    }

    pub fn set_interior_color(&mut self, rgba: [u8; 4]) -> bool {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetColor)(self.h, INTERIOR, rgba[0] as u32, rgba[1] as u32, rgba[2] as u32, rgba[3] as u32) != 0 }
    }

    pub fn color(&self) -> Option<[u8; 4]> {
        let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
        // SAFETY: valid annotation.
        let ok = unsafe { (api().FPDFAnnot_GetColor)(self.h, COLOR, &mut r, &mut g, &mut b, &mut a) };
        (ok != 0).then_some([r as u8, g as u8, b as u8, a as u8])
    }

    pub fn add_quad(&mut self, r: PdfRect) -> bool {
        // Order: top-left, top-right, bottom-left, bottom-right (as readers expect).
        let q = FS_QUADPOINTSF {
            x1: r.left,
            y1: r.top,
            x2: r.right,
            y2: r.top,
            x3: r.left,
            y3: r.bottom,
            x4: r.right,
            y4: r.bottom,
        };
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_AppendAttachmentPoints)(self.h, &q) != 0 }
    }

    pub fn quads(&self) -> Vec<PdfRect> {
        let mut out = Vec::new();
        // SAFETY: valid annotation.
        unsafe {
            let n = (api().FPDFAnnot_CountAttachmentPoints)(self.h);
            for i in 0..n {
                let mut q = FS_QUADPOINTSF::default();
                if (api().FPDFAnnot_GetAttachmentPoints)(self.h, i, &mut q) != 0 {
                    let xs = [q.x1, q.x2, q.x3, q.x4];
                    let ys = [q.y1, q.y2, q.y3, q.y4];
                    out.push(PdfRect::new(
                        xs.iter().cloned().fold(f32::MAX, f32::min),
                        ys.iter().cloned().fold(f32::MAX, f32::min),
                        xs.iter().cloned().fold(f32::MIN, f32::max),
                        ys.iter().cloned().fold(f32::MIN, f32::max),
                    ));
                }
            }
        }
        out
    }

    pub fn set_border(&mut self, width: f32) -> bool {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetBorder)(self.h, 0.0, 0.0, width) != 0 }
    }

    pub fn set_string(&mut self, key: &str, value: &str) -> bool {
        let k = CString::new(key).unwrap_or_default();
        let w = wide(value);
        // SAFETY: valid annotation and strings.
        unsafe { (api().FPDFAnnot_SetStringValue)(self.h, k.as_ptr(), w.as_ptr()) != 0 }
    }

    pub fn string(&self, key: &str) -> String {
        let k = CString::new(key).unwrap_or_default();
        read_utf16(|b, l| {
            // SAFETY: buffer of `l` bytes or null.
            unsafe { (api().FPDFAnnot_GetStringValue)(self.h, k.as_ptr(), b, l) }
        })
    }

    pub fn add_ink_stroke(&mut self, points: &[(f32, f32)]) -> bool {
        let pts: Vec<FS_POINTF> = points.iter().map(|&(x, y)| FS_POINTF { x, y }).collect();
        // SAFETY: valid annotation; points slice alive for the call.
        unsafe { (api().FPDFAnnot_AddInkStroke)(self.h, pts.as_ptr(), pts.len()) >= 0 }
    }

    /// Sets the normal appearance stream (PDF content operators).
    pub fn set_appearance(&mut self, content: &str) -> bool {
        let w = wide(content);
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetAP)(self.h, AP_NORMAL, w.as_ptr()) != 0 }
    }

    pub fn flags(&self) -> i32 {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_GetFlags)(self.h) }
    }

    pub fn set_flags(&mut self, flags: i32) {
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_SetFlags)(self.h, flags) };
    }

    /// Adds a page object to the annotation's appearance (stamps).
    pub fn append_object(&mut self, mut obj: PageObject) -> bool {
        // SAFETY: the annotation takes ownership on success.
        let ok = unsafe { (api().FPDFAnnot_AppendObject)(self.h, obj.h) != 0 };
        if ok {
            obj.owned = false;
        }
        ok
    }

    pub fn has_key(&self, key: &str) -> bool {
        let k = CString::new(key).unwrap_or_default();
        // SAFETY: valid annotation.
        unsafe { (api().FPDFAnnot_HasKey)(self.h, k.as_ptr()) != 0 }
    }
}

/// The text layer of a page.
pub struct TextPage<'p> {
    pub(crate) h: FPDF_TEXTPAGE,
    _page: std::marker::PhantomData<&'p ()>,
}

impl Drop for TextPage<'_> {
    fn drop(&mut self) {
        // SAFETY: loaded once, closed once.
        unsafe { (api().FPDFText_ClosePage)(self.h) }
    }
}

/// One character of the text layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextChar {
    pub ch: char,
    /// Tight glyph box (empty for spaces and generated characters).
    pub rect: PdfRect,
    /// Box covering the whole line height (for selection).
    pub loose: PdfRect,
    pub size: f32,
}

impl TextPage<'_> {
    pub fn count(&self) -> usize {
        // SAFETY: valid text page.
        unsafe { (api().FPDFText_CountChars)(self.h).max(0) as usize }
    }

    /// All characters with their boxes.
    pub fn chars(&self) -> Vec<TextChar> {
        let n = self.count();
        let mut out = Vec::with_capacity(n);
        // SAFETY: indices below the count.
        unsafe {
            for i in 0..n as c_int {
                let u = (api().FPDFText_GetUnicode)(self.h, i);
                let ch = char::from_u32(u).unwrap_or('\u{FFFD}');
                let (mut l, mut r, mut b, mut t) = (0f64, 0f64, 0f64, 0f64);
                (api().FPDFText_GetCharBox)(self.h, i, &mut l, &mut r, &mut b, &mut t);
                let mut lr = FS_RECTF::default();
                (api().FPDFText_GetLooseCharBox)(self.h, i, &mut lr);
                let size = (api().FPDFText_GetFontSize)(self.h, i) as f32;
                out.push(TextChar {
                    ch,
                    rect: PdfRect::new(l as f32, b as f32, r as f32, t as f32),
                    loose: PdfRect::from_fs(lr),
                    size,
                });
            }
        }
        out
    }

    pub fn text(&self) -> String {
        let n = self.count();
        if n == 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n + 1];
        // SAFETY: buffer holds count + 1 units.
        let got = unsafe { (api().FPDFText_GetText)(self.h, 0, n as c_int, buf.as_mut_ptr()) }.max(0) as usize;
        let end = buf[..got.min(buf.len())].iter().position(|&c| c == 0).unwrap_or(got.min(buf.len()));
        String::from_utf16_lossy(&buf[..end])
    }

    pub fn char_origin(&self, i: usize) -> Option<(f32, f32)> {
        let (mut x, mut y) = (0f64, 0f64);
        // SAFETY: valid text page.
        let ok = unsafe { (api().FPDFText_GetCharOrigin)(self.h, i as c_int, &mut x, &mut y) };
        (ok != 0).then_some((x as f32, y as f32))
    }

    pub fn char_matrix(&self, i: usize) -> Option<[f32; 6]> {
        let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
        // SAFETY: valid text page.
        let ok = unsafe { (api().FPDFText_GetMatrix)(self.h, i as c_int, &mut m) };
        (ok != 0).then_some([m.a, m.b, m.c, m.d, m.e, m.f])
    }

    /// The text object a character comes from (borrowed from the page).
    pub fn char_object(&self, i: usize) -> Option<PageObject> {
        // SAFETY: valid text page.
        let h = unsafe { (api().FPDFText_GetTextObject)(self.h, i as c_int) };
        (!h.is_null()).then_some(PageObject { h, owned: false })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny one-page PDF with the given content stream (Helvetica as F1).
    pub fn simple_pdf(content: &str, rotate: i32) -> Vec<u8> {
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Rotate {rotate} /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        objs.push(format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), content));
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
        );
        out
    }

    #[test]
    fn open_render_and_text() {
        let _g = lock();
        let pdf = simple_pdf("BT /F1 24 Tf 72 700 Td (Hello PDFKitForge) Tj ET", 0);
        let doc = Document::open(pdf, "").unwrap();
        assert_eq!(doc.page_count(), 1);
        let page = doc.page(0).unwrap();
        assert_eq!((page.width(), page.height()), (612.0, 792.0));
        let tp = page.text().unwrap();
        assert!(tp.text().contains("Hello PDFKitForge"));
        let img = page
            .render(&RenderRequest { scale: 0.5, region: None, opts: RenderOpts::default() })
            .unwrap();
        assert_eq!((img.width, img.height), (306, 396));
        // Some dark pixels where the text is.
        assert!(img.pixels.chunks(4).any(|p| p[0] < 100));
    }

    #[test]
    fn broken_and_empty_files_fail_cleanly() {
        let _g = lock();
        assert!(matches!(Document::open(Vec::new(), ""), Err(OpenError::Broken(_))));
        assert!(matches!(Document::open(b"not a pdf at all".to_vec(), ""), Err(OpenError::Broken(_))));
    }

    #[test]
    fn geometry_matches_text_positions_for_every_rotation() {
        let _g = lock();
        for rot in 0..4 {
            let pdf = simple_pdf("BT /F1 24 Tf 100 600 Td (X) Tj ET", rot * 90);
            let doc = Document::open(pdf, "").unwrap();
            let page = doc.page(0).unwrap();
            let g = page.geom();
            assert_eq!(g.rotation, rot as u8);
            let tp = page.text().unwrap();
            let c = tp.chars()[0];
            let (cx, cy) = ((c.rect.left + c.rect.right) / 2.0, (c.rect.bottom + c.rect.top) / 2.0);
            // Render and check that the glyph is where the geometry says.
            let img = page.render(&RenderRequest { scale: 1.0, region: None, opts: RenderOpts::default() }).unwrap();
            let (u, v) = g.to_display(cx, cy);
            let mut dark = false;
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let x = (u as i32 + dx).clamp(0, img.width as i32 - 1) as usize;
                    let y = (v as i32 + dy).clamp(0, img.height as i32 - 1) as usize;
                    if img.pixels[(y * img.width as usize + x) * 4] < 128 {
                        dark = true;
                    }
                }
            }
            assert!(dark, "rotation {rot}: glyph not at ({u},{v})");
            let (x, y) = g.to_page(u, v);
            assert!((x - cx).abs() < 0.01 && (y - cy).abs() < 0.01);
        }
    }
}
