//! The C interface of PDFium (the PDF engine of the Chromium project, BSD /
//! Apache licensed), loaded from pdfium.dll at run time.
//!
//! Only the functions PDFKitForge uses are bound. PDFium is not thread-safe:
//! every call must happen while holding [`super::lock`].

#![allow(non_snake_case, non_camel_case_types, dead_code, clippy::upper_case_acronyms)]

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::sync::OnceLock;

pub type Handle = *mut c_void;
pub type FPDF_DOCUMENT = Handle;
pub type FPDF_PAGE = Handle;
pub type FPDF_BITMAP = Handle;
pub type FPDF_TEXTPAGE = Handle;
pub type FPDF_PAGEOBJECT = Handle;
pub type FPDF_FONT = Handle;
pub type FPDF_ANNOTATION = Handle;
pub type FPDF_FORMHANDLE = Handle;
pub type FPDF_BOOKMARK = Handle;
pub type FPDF_DEST = Handle;
pub type FPDF_ACTION = Handle;
pub type FPDF_LINK = Handle;
pub type FPDF_SIGNATURE = Handle;
pub type FPDF_PATHSEGMENT = Handle;
pub type FPDF_CLIPPATH = Handle;
pub type FPDF_PAGEOBJECTMARK = Handle;
pub type FPDF_BOOL = c_int;
pub type FPDF_WIDESTRING = *const u16;
pub type FPDF_BYTESTRING = *const c_char;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FS_RECTF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FS_POINTF {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FS_SIZEF {
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FS_QUADPOINTSF {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub x3: f32,
    pub y3: f32,
    pub x4: f32,
    pub y4: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FS_MATRIX {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

#[repr(C)]
pub struct FPDF_LIBRARY_CONFIG {
    pub version: c_int,
    pub m_pUserFontPaths: *const *const c_char,
    pub m_pIsolate: *mut c_void,
    pub m_v8EmbedderSlot: c_uint,
    pub m_pPlatform: *mut c_void,
    pub m_RendererType: c_int,
}

#[repr(C)]
pub struct FPDF_FILEWRITE {
    pub version: c_int,
    pub WriteBlock:
        Option<unsafe extern "C" fn(*mut FPDF_FILEWRITE, *const c_void, c_ulong) -> c_int>,
}

#[repr(C)]
pub struct FPDF_FILEACCESS {
    pub m_FileLen: c_ulong,
    pub m_GetBlock:
        Option<unsafe extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int>,
    pub m_Param: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FPDF_SYSTEMTIME {
    pub wYear: u16,
    pub wMonth: u16,
    pub wDayOfWeek: u16,
    pub wDay: u16,
    pub wHour: u16,
    pub wMinute: u16,
    pub wSecond: u16,
    pub wMilliseconds: u16,
}

type Cb = Option<unsafe extern "C" fn()>;

/// The form-fill callbacks. Version 1 without JavaScript or XFA; every
/// callback is optional and PDFium checks before calling.
#[repr(C)]
pub struct FPDF_FORMFILLINFO {
    pub version: c_int,
    pub Release: Cb,
    pub FFI_Invalidate: Cb,
    pub FFI_OutputSelectedRect: Cb,
    pub FFI_SetCursor: Cb,
    pub FFI_SetTimer: Option<unsafe extern "C" fn(*mut FPDF_FORMFILLINFO, c_int, Cb) -> c_int>,
    pub FFI_KillTimer: Option<unsafe extern "C" fn(*mut FPDF_FORMFILLINFO, c_int)>,
    pub FFI_GetLocalTime: Option<unsafe extern "C" fn(*mut FPDF_FORMFILLINFO) -> FPDF_SYSTEMTIME>,
    pub FFI_OnChange: Cb,
    pub FFI_GetPage: Cb,
    pub FFI_GetCurrentPage: Cb,
    pub FFI_GetRotation: Cb,
    pub FFI_ExecuteNamedAction: Cb,
    pub FFI_SetTextFieldFocus: Cb,
    pub FFI_DoURIAction: Cb,
    pub FFI_DoGoToAction: Cb,
    pub m_pJsPlatform: *mut c_void,
    pub xfa_disabled: FPDF_BOOL,
    // Version 2 fields, unused (kept zero so the size matches the header).
    pub rest: [Cb; 17],
}

// Annotation subtypes.
pub const ANNOT_TEXT: c_int = 1;
pub const ANNOT_LINK: c_int = 2;
pub const ANNOT_FREETEXT: c_int = 3;
pub const ANNOT_LINE: c_int = 4;
pub const ANNOT_SQUARE: c_int = 5;
pub const ANNOT_CIRCLE: c_int = 6;
pub const ANNOT_HIGHLIGHT: c_int = 9;
pub const ANNOT_UNDERLINE: c_int = 10;
pub const ANNOT_SQUIGGLY: c_int = 11;
pub const ANNOT_STRIKEOUT: c_int = 12;
pub const ANNOT_STAMP: c_int = 13;
pub const ANNOT_INK: c_int = 15;
pub const ANNOT_POPUP: c_int = 16;
pub const ANNOT_WIDGET: c_int = 20;
pub const ANNOT_REDACT: c_int = 28;

// Form field types.
pub const FIELD_UNKNOWN: c_int = 0;
pub const FIELD_PUSHBUTTON: c_int = 1;
pub const FIELD_CHECKBOX: c_int = 2;
pub const FIELD_RADIOBUTTON: c_int = 3;
pub const FIELD_COMBOBOX: c_int = 4;
pub const FIELD_LISTBOX: c_int = 5;
pub const FIELD_TEXTFIELD: c_int = 6;
pub const FIELD_SIGNATURE: c_int = 7;

// Page object types.
pub const OBJ_TEXT: c_int = 1;
pub const OBJ_PATH: c_int = 2;
pub const OBJ_IMAGE: c_int = 3;
pub const OBJ_SHADING: c_int = 4;
pub const OBJ_FORM: c_int = 5;

// Render flags.
pub const FPDF_ANNOT: c_int = 0x01;
pub const FPDF_LCD_TEXT: c_int = 0x02;
pub const FPDF_GRAYSCALE: c_int = 0x08;
pub const FPDF_REVERSE_BYTE_ORDER: c_int = 0x10;
pub const FPDF_PRINTING: c_int = 0x800;

// Bitmap formats.
pub const BITMAP_BGRA: c_int = 4;
pub const BITMAP_BGRX: c_int = 3;

// Save flags.
pub const FPDF_INCREMENTAL: c_ulong = 1;
pub const FPDF_NO_INCREMENTAL: c_ulong = 2;
pub const FPDF_REMOVE_SECURITY: c_ulong = 3;

// Annotation colour types and appearance modes.
pub const COLOR: c_int = 0;
pub const INTERIOR: c_int = 1;
pub const AP_NORMAL: c_int = 0;

// Annotation flags.
pub const ANNOT_FLAG_HIDDEN: c_int = 1 << 1;
pub const ANNOT_FLAG_PRINT: c_int = 1 << 2;

// Text render modes.
pub const TEXT_RENDER_FILL: c_int = 0;
pub const TEXT_RENDER_INVISIBLE: c_int = 3;

// Path fill modes.
pub const FILL_NONE: c_int = 0;
pub const FILL_ALTERNATE: c_int = 1;
pub const FILL_WINDING: c_int = 2;

// Path segment types.
pub const SEGMENT_LINETO: c_int = 0;
pub const SEGMENT_BEZIERTO: c_int = 1;
pub const SEGMENT_MOVETO: c_int = 2;

// Action types.
pub const ACTION_GOTO: c_ulong = 1;
pub const ACTION_REMOTEGOTO: c_ulong = 2;
pub const ACTION_URI: c_ulong = 3;
pub const ACTION_LAUNCH: c_ulong = 4;

// Font types for FPDFText_LoadFont.
pub const FONT_TRUETYPE: c_int = 2;

// Errors from FPDF_GetLastError.
pub const ERR_SUCCESS: c_ulong = 0;
pub const ERR_UNKNOWN: c_ulong = 1;
pub const ERR_FILE: c_ulong = 2;
pub const ERR_FORMAT: c_ulong = 3;
pub const ERR_PASSWORD: c_ulong = 4;
pub const ERR_SECURITY: c_ulong = 5;
pub const ERR_PAGE: c_ulong = 6;

macro_rules! pdfium_api {
    ($( fn $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) $(-> $ret:ty)? ; )*) => {
        /// Function pointers into pdfium.dll.
        pub struct Api {
            $( pub $name: unsafe extern "C" fn($($ty),*) $(-> $ret)?, )*
        }

        impl Api {
            /// SAFETY: `lib` must be a loaded pdfium.dll that stays loaded.
            unsafe fn load(lib: windows::Win32::Foundation::HMODULE) -> Result<Api, String> {
                use windows::core::PCSTR;
                use windows::Win32::System::LibraryLoader::GetProcAddress;
                Ok(Api {
                    $( $name: {
                        let name = concat!(stringify!($name), "\0");
                        match GetProcAddress(lib, PCSTR(name.as_ptr())) {
                            Some(f) => std::mem::transmute::<
                                unsafe extern "system" fn() -> isize,
                                unsafe extern "C" fn($($ty),*) $(-> $ret)?,
                            >(f),
                            None => return Err(format!(
                                "pdfium.dll has no {}", stringify!($name)
                            )),
                        }
                    }, )*
                })
            }
        }
    };
}

pdfium_api! {
    fn FPDF_InitLibraryWithConfig(config: *const FPDF_LIBRARY_CONFIG);
    fn FPDF_LoadMemDocument64(data: *const c_void, size: usize, password: FPDF_BYTESTRING) -> FPDF_DOCUMENT;
    fn FPDF_CreateNewDocument() -> FPDF_DOCUMENT;
    fn FPDF_CloseDocument(doc: FPDF_DOCUMENT);
    fn FPDF_GetLastError() -> c_ulong;
    fn FPDF_GetPageCount(doc: FPDF_DOCUMENT) -> c_int;
    fn FPDF_GetPageSizeByIndexF(doc: FPDF_DOCUMENT, index: c_int, size: *mut FS_SIZEF) -> FPDF_BOOL;
    fn FPDF_GetDocPermissions(doc: FPDF_DOCUMENT) -> c_ulong;
    fn FPDF_GetSecurityHandlerRevision(doc: FPDF_DOCUMENT) -> c_int;
    fn FPDF_GetFileVersion(doc: FPDF_DOCUMENT, version: *mut c_int) -> FPDF_BOOL;
    fn FPDF_GetMetaText(doc: FPDF_DOCUMENT, tag: FPDF_BYTESTRING, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDF_GetPageLabel(doc: FPDF_DOCUMENT, index: c_int, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDF_GetFormType(doc: FPDF_DOCUMENT) -> c_int;
    fn FPDF_SaveAsCopy(doc: FPDF_DOCUMENT, write: *mut FPDF_FILEWRITE, flags: c_ulong) -> FPDF_BOOL;
    fn FPDF_GetTrailerEnds(doc: FPDF_DOCUMENT, buffer: *mut c_uint, len: c_ulong) -> c_ulong;

    fn FPDF_LoadPage(doc: FPDF_DOCUMENT, index: c_int) -> FPDF_PAGE;
    fn FPDF_ClosePage(page: FPDF_PAGE);
    fn FPDF_GetPageWidthF(page: FPDF_PAGE) -> f32;
    fn FPDF_GetPageHeightF(page: FPDF_PAGE) -> f32;
    fn FPDF_GetPageBoundingBox(page: FPDF_PAGE, rect: *mut FS_RECTF) -> FPDF_BOOL;
    fn FPDFPage_GetRotation(page: FPDF_PAGE) -> c_int;
    fn FPDFPage_SetRotation(page: FPDF_PAGE, rotate: c_int);
    fn FPDFPage_GetMediaBox(page: FPDF_PAGE, l: *mut f32, b: *mut f32, r: *mut f32, t: *mut f32) -> FPDF_BOOL;
    fn FPDFPage_GetCropBox(page: FPDF_PAGE, l: *mut f32, b: *mut f32, r: *mut f32, t: *mut f32) -> FPDF_BOOL;
    fn FPDFPage_SetMediaBox(page: FPDF_PAGE, l: f32, b: f32, r: f32, t: f32);
    fn FPDFPage_SetCropBox(page: FPDF_PAGE, l: f32, b: f32, r: f32, t: f32);
    fn FPDFPage_New(doc: FPDF_DOCUMENT, index: c_int, width: f64, height: f64) -> FPDF_PAGE;
    fn FPDFPage_Delete(doc: FPDF_DOCUMENT, index: c_int);
    fn FPDF_MovePages(doc: FPDF_DOCUMENT, indices: *const c_int, len: c_ulong, dest: c_int) -> FPDF_BOOL;
    fn FPDF_ImportPagesByIndex(dest: FPDF_DOCUMENT, src: FPDF_DOCUMENT, indices: *const c_int, len: c_ulong, index: c_int) -> FPDF_BOOL;
    fn FPDF_ImportNPagesToOne(src: FPDF_DOCUMENT, w: f32, h: f32, nx: usize, ny: usize) -> FPDF_DOCUMENT;
    fn FPDFPage_Flatten(page: FPDF_PAGE, flag: c_int) -> c_int;
    fn FPDFPage_GenerateContent(page: FPDF_PAGE) -> FPDF_BOOL;
    fn FPDFPage_TransFormWithClip(page: FPDF_PAGE, matrix: *const FS_MATRIX, clip: *const FS_RECTF) -> FPDF_BOOL;

    fn FPDFBitmap_CreateEx(w: c_int, h: c_int, format: c_int, first_scan: *mut c_void, stride: c_int) -> FPDF_BITMAP;
    fn FPDFBitmap_Destroy(bitmap: FPDF_BITMAP);
    fn FPDFBitmap_FillRect(bitmap: FPDF_BITMAP, l: c_int, t: c_int, w: c_int, h: c_int, color: c_ulong) -> FPDF_BOOL;
    fn FPDFBitmap_GetBuffer(bitmap: FPDF_BITMAP) -> *mut c_void;
    fn FPDFBitmap_GetWidth(bitmap: FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetHeight(bitmap: FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetStride(bitmap: FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetFormat(bitmap: FPDF_BITMAP) -> c_int;
    fn FPDF_RenderPageBitmap(bitmap: FPDF_BITMAP, page: FPDF_PAGE, x: c_int, y: c_int, w: c_int, h: c_int, rotate: c_int, flags: c_int);
    fn FPDF_FFLDraw(form: FPDF_FORMHANDLE, bitmap: FPDF_BITMAP, page: FPDF_PAGE, x: c_int, y: c_int, w: c_int, h: c_int, rotate: c_int, flags: c_int);

    fn FPDFPage_CountObjects(page: FPDF_PAGE) -> c_int;
    fn FPDFPage_GetObject(page: FPDF_PAGE, index: c_int) -> FPDF_PAGEOBJECT;
    fn FPDFPage_InsertObject(page: FPDF_PAGE, obj: FPDF_PAGEOBJECT);
    fn FPDFPage_InsertObjectAtIndex(page: FPDF_PAGE, obj: FPDF_PAGEOBJECT, index: usize) -> FPDF_BOOL;
    fn FPDFPage_RemoveObject(page: FPDF_PAGE, obj: FPDF_PAGEOBJECT) -> FPDF_BOOL;
    fn FPDFPageObj_Destroy(obj: FPDF_PAGEOBJECT);
    fn FPDFPageObj_GetType(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetBounds(obj: FPDF_PAGEOBJECT, l: *mut f32, b: *mut f32, r: *mut f32, t: *mut f32) -> FPDF_BOOL;
    fn FPDFPageObj_GetMatrix(obj: FPDF_PAGEOBJECT, m: *mut FS_MATRIX) -> FPDF_BOOL;
    fn FPDFPageObj_SetMatrix(obj: FPDF_PAGEOBJECT, m: *const FS_MATRIX) -> FPDF_BOOL;
    fn FPDFPageObj_Transform(obj: FPDF_PAGEOBJECT, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64);
    fn FPDFPageObj_SetFillColor(obj: FPDF_PAGEOBJECT, r: c_uint, g: c_uint, b: c_uint, a: c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_GetFillColor(obj: FPDF_PAGEOBJECT, r: *mut c_uint, g: *mut c_uint, b: *mut c_uint, a: *mut c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_SetStrokeColor(obj: FPDF_PAGEOBJECT, r: c_uint, g: c_uint, b: c_uint, a: c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_SetStrokeWidth(obj: FPDF_PAGEOBJECT, width: f32) -> FPDF_BOOL;
    fn FPDFPageObj_SetLineJoin(obj: FPDF_PAGEOBJECT, join: c_int) -> FPDF_BOOL;
    fn FPDFPageObj_SetLineCap(obj: FPDF_PAGEOBJECT, cap: c_int) -> FPDF_BOOL;
    fn FPDFPageObj_SetBlendMode(obj: FPDF_PAGEOBJECT, mode: FPDF_BYTESTRING);
    fn FPDFPageObj_CreateNewPath(x: f32, y: f32) -> FPDF_PAGEOBJECT;
    fn FPDFPageObj_CreateNewRect(x: f32, y: f32, w: f32, h: f32) -> FPDF_PAGEOBJECT;
    fn FPDFPath_MoveTo(path: FPDF_PAGEOBJECT, x: f32, y: f32) -> FPDF_BOOL;
    fn FPDFPath_LineTo(path: FPDF_PAGEOBJECT, x: f32, y: f32) -> FPDF_BOOL;
    fn FPDFPath_BezierTo(path: FPDF_PAGEOBJECT, x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32) -> FPDF_BOOL;
    fn FPDFPath_Close(path: FPDF_PAGEOBJECT) -> FPDF_BOOL;
    fn FPDFPath_SetDrawMode(path: FPDF_PAGEOBJECT, fill: c_int, stroke: FPDF_BOOL) -> FPDF_BOOL;
    // Reading paths back (redaction splits drawings at the marked areas).
    fn FPDFPath_CountSegments(path: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPath_GetPathSegment(path: FPDF_PAGEOBJECT, index: c_int) -> FPDF_PATHSEGMENT;
    fn FPDFPathSegment_GetPoint(seg: FPDF_PATHSEGMENT, x: *mut f32, y: *mut f32) -> FPDF_BOOL;
    fn FPDFPathSegment_GetType(seg: FPDF_PATHSEGMENT) -> c_int;
    fn FPDFPathSegment_GetClose(seg: FPDF_PATHSEGMENT) -> FPDF_BOOL;
    fn FPDFPath_GetDrawMode(path: FPDF_PAGEOBJECT, fill: *mut c_int, stroke: *mut FPDF_BOOL) -> FPDF_BOOL;
    fn FPDFPageObj_GetStrokeWidth(obj: FPDF_PAGEOBJECT, width: *mut f32) -> FPDF_BOOL;
    fn FPDFPageObj_GetStrokeColor(obj: FPDF_PAGEOBJECT, r: *mut c_uint, g: *mut c_uint, b: *mut c_uint, a: *mut c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_GetLineJoin(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetLineCap(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetDashCount(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetDashArray(obj: FPDF_PAGEOBJECT, dash: *mut f32, count: usize) -> FPDF_BOOL;
    fn FPDFPageObj_GetDashPhase(obj: FPDF_PAGEOBJECT, phase: *mut f32) -> FPDF_BOOL;
    fn FPDFPageObj_SetDashArray(obj: FPDF_PAGEOBJECT, dash: *const f32, count: usize, phase: f32) -> FPDF_BOOL;
    fn FPDFPageObj_GetClipPath(obj: FPDF_PAGEOBJECT) -> FPDF_CLIPPATH;
    fn FPDFPageObj_TransformClipPath(obj: FPDF_PAGEOBJECT, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64);
    fn FPDFPageObj_CountMarks(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetMark(obj: FPDF_PAGEOBJECT, index: c_ulong) -> FPDF_PAGEOBJECTMARK;
    fn FPDFPageObj_RemoveMark(obj: FPDF_PAGEOBJECT, mark: FPDF_PAGEOBJECTMARK) -> FPDF_BOOL;
    fn FPDFPageObj_GetMarkedContentID(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObjMark_GetParamStringValue(mark: FPDF_PAGEOBJECTMARK, key: FPDF_BYTESTRING, buffer: *mut c_void, buflen: c_ulong, out_buflen: *mut c_ulong) -> FPDF_BOOL;
    fn FPDFPageObjMark_RemoveParam(obj: FPDF_PAGEOBJECT, mark: FPDF_PAGEOBJECTMARK, key: FPDF_BYTESTRING) -> FPDF_BOOL;
    fn FPDFClipPath_CountPaths(clip: FPDF_CLIPPATH) -> c_int;
    fn FPDFClipPath_CountPathSegments(clip: FPDF_CLIPPATH, path_index: c_int) -> c_int;
    fn FPDFClipPath_GetPathSegment(clip: FPDF_CLIPPATH, path_index: c_int, segment_index: c_int) -> FPDF_PATHSEGMENT;
    fn FPDFPageObj_NewImageObj(doc: FPDF_DOCUMENT) -> FPDF_PAGEOBJECT;
    fn FPDFImageObj_SetBitmap(pages: *mut FPDF_PAGE, count: c_int, obj: FPDF_PAGEOBJECT, bitmap: FPDF_BITMAP) -> FPDF_BOOL;
    fn FPDFImageObj_LoadJpegFileInline(pages: *mut FPDF_PAGE, count: c_int, obj: FPDF_PAGEOBJECT, access: *mut FPDF_FILEACCESS) -> FPDF_BOOL;
    fn FPDFImageObj_GetBitmap(obj: FPDF_PAGEOBJECT) -> FPDF_BITMAP;
    fn FPDFImageObj_GetRenderedBitmap(doc: FPDF_DOCUMENT, page: FPDF_PAGE, obj: FPDF_PAGEOBJECT) -> FPDF_BITMAP;
    fn FPDFImageObj_GetImagePixelSize(obj: FPDF_PAGEOBJECT, w: *mut c_uint, h: *mut c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_NewTextObj(doc: FPDF_DOCUMENT, font: FPDF_BYTESTRING, size: f32) -> FPDF_PAGEOBJECT;
    fn FPDFPageObj_CreateTextObj(doc: FPDF_DOCUMENT, font: FPDF_FONT, size: f32) -> FPDF_PAGEOBJECT;
    fn FPDFText_SetText(obj: FPDF_PAGEOBJECT, text: FPDF_WIDESTRING) -> FPDF_BOOL;
    fn FPDFText_LoadFont(doc: FPDF_DOCUMENT, data: *const u8, size: u32, font_type: c_int, cid: FPDF_BOOL) -> FPDF_FONT;
    fn FPDFText_LoadStandardFont(doc: FPDF_DOCUMENT, font: FPDF_BYTESTRING) -> FPDF_FONT;
    fn FPDFFont_Close(font: FPDF_FONT);
    fn FPDFTextObj_SetTextRenderMode(obj: FPDF_PAGEOBJECT, mode: c_int) -> FPDF_BOOL;
    fn FPDFTextObj_GetTextRenderMode(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFTextObj_GetFont(obj: FPDF_PAGEOBJECT) -> FPDF_FONT;
    fn FPDFTextObj_GetFontSize(obj: FPDF_PAGEOBJECT, size: *mut f32) -> FPDF_BOOL;
    fn FPDFTextObj_GetText(obj: FPDF_PAGEOBJECT, text_page: FPDF_TEXTPAGE, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFFormObj_CountObjects(obj: FPDF_PAGEOBJECT) -> c_int;
    fn FPDFFormObj_GetObject(obj: FPDF_PAGEOBJECT, index: c_ulong) -> FPDF_PAGEOBJECT;
    fn FPDFFormObj_RemoveObject(form: FPDF_PAGEOBJECT, obj: FPDF_PAGEOBJECT) -> FPDF_BOOL;

    fn FPDFText_LoadPage(page: FPDF_PAGE) -> FPDF_TEXTPAGE;
    fn FPDFText_ClosePage(text_page: FPDF_TEXTPAGE);
    fn FPDFText_CountChars(text_page: FPDF_TEXTPAGE) -> c_int;
    fn FPDFText_GetUnicode(text_page: FPDF_TEXTPAGE, index: c_int) -> c_uint;
    fn FPDFText_GetFontSize(text_page: FPDF_TEXTPAGE, index: c_int) -> f64;
    fn FPDFText_GetCharBox(text_page: FPDF_TEXTPAGE, index: c_int, l: *mut f64, r: *mut f64, b: *mut f64, t: *mut f64) -> FPDF_BOOL;
    fn FPDFText_GetLooseCharBox(text_page: FPDF_TEXTPAGE, index: c_int, rect: *mut FS_RECTF) -> FPDF_BOOL;
    fn FPDFText_GetCharOrigin(text_page: FPDF_TEXTPAGE, index: c_int, x: *mut f64, y: *mut f64) -> FPDF_BOOL;
    fn FPDFText_GetMatrix(text_page: FPDF_TEXTPAGE, index: c_int, m: *mut FS_MATRIX) -> FPDF_BOOL;
    fn FPDFText_GetTextObject(text_page: FPDF_TEXTPAGE, index: c_int) -> FPDF_PAGEOBJECT;
    fn FPDFText_GetText(text_page: FPDF_TEXTPAGE, start: c_int, count: c_int, result: *mut u16) -> c_int;

    fn FPDFBookmark_GetFirstChild(doc: FPDF_DOCUMENT, bookmark: FPDF_BOOKMARK) -> FPDF_BOOKMARK;
    fn FPDFBookmark_GetNextSibling(doc: FPDF_DOCUMENT, bookmark: FPDF_BOOKMARK) -> FPDF_BOOKMARK;
    fn FPDFBookmark_GetTitle(bookmark: FPDF_BOOKMARK, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDFBookmark_GetDest(doc: FPDF_DOCUMENT, bookmark: FPDF_BOOKMARK) -> FPDF_DEST;
    fn FPDFBookmark_GetAction(bookmark: FPDF_BOOKMARK) -> FPDF_ACTION;
    fn FPDFAction_GetType(action: FPDF_ACTION) -> c_ulong;
    fn FPDFAction_GetDest(doc: FPDF_DOCUMENT, action: FPDF_ACTION) -> FPDF_DEST;
    fn FPDFAction_GetURIPath(doc: FPDF_DOCUMENT, action: FPDF_ACTION, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDFDest_GetDestPageIndex(doc: FPDF_DOCUMENT, dest: FPDF_DEST) -> c_int;
    fn FPDFDest_GetLocationInPage(dest: FPDF_DEST, has_x: *mut FPDF_BOOL, has_y: *mut FPDF_BOOL, has_zoom: *mut FPDF_BOOL, x: *mut f32, y: *mut f32, zoom: *mut f32) -> FPDF_BOOL;
    fn FPDFLink_GetLinkAtPoint(page: FPDF_PAGE, x: f64, y: f64) -> FPDF_LINK;
    fn FPDFLink_GetDest(doc: FPDF_DOCUMENT, link: FPDF_LINK) -> FPDF_DEST;
    fn FPDFLink_GetAction(link: FPDF_LINK) -> FPDF_ACTION;
    fn FPDFLink_GetAnnotRect(link: FPDF_LINK, rect: *mut FS_RECTF) -> FPDF_BOOL;

    fn FPDFPage_CreateAnnot(page: FPDF_PAGE, subtype: c_int) -> FPDF_ANNOTATION;
    fn FPDFPage_GetAnnotCount(page: FPDF_PAGE) -> c_int;
    fn FPDFPage_GetAnnot(page: FPDF_PAGE, index: c_int) -> FPDF_ANNOTATION;
    fn FPDFPage_CloseAnnot(annot: FPDF_ANNOTATION);
    fn FPDFPage_RemoveAnnot(page: FPDF_PAGE, index: c_int) -> FPDF_BOOL;
    fn FPDFAnnot_GetSubtype(annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_SetColor(annot: FPDF_ANNOTATION, kind: c_int, r: c_uint, g: c_uint, b: c_uint, a: c_uint) -> FPDF_BOOL;
    fn FPDFAnnot_GetColor(annot: FPDF_ANNOTATION, kind: c_int, r: *mut c_uint, g: *mut c_uint, b: *mut c_uint, a: *mut c_uint) -> FPDF_BOOL;
    fn FPDFAnnot_AppendAttachmentPoints(annot: FPDF_ANNOTATION, quad: *const FS_QUADPOINTSF) -> FPDF_BOOL;
    fn FPDFAnnot_CountAttachmentPoints(annot: FPDF_ANNOTATION) -> usize;
    fn FPDFAnnot_GetAttachmentPoints(annot: FPDF_ANNOTATION, index: usize, quad: *mut FS_QUADPOINTSF) -> FPDF_BOOL;
    fn FPDFAnnot_SetRect(annot: FPDF_ANNOTATION, rect: *const FS_RECTF) -> FPDF_BOOL;
    fn FPDFAnnot_GetRect(annot: FPDF_ANNOTATION, rect: *mut FS_RECTF) -> FPDF_BOOL;
    fn FPDFAnnot_SetBorder(annot: FPDF_ANNOTATION, hr: f32, vr: f32, width: f32) -> FPDF_BOOL;
    fn FPDFAnnot_SetStringValue(annot: FPDF_ANNOTATION, key: FPDF_BYTESTRING, value: FPDF_WIDESTRING) -> FPDF_BOOL;
    fn FPDFAnnot_GetStringValue(annot: FPDF_ANNOTATION, key: FPDF_BYTESTRING, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_HasKey(annot: FPDF_ANNOTATION, key: FPDF_BYTESTRING) -> FPDF_BOOL;
    fn FPDFAnnot_AddInkStroke(annot: FPDF_ANNOTATION, points: *const FS_POINTF, count: usize) -> c_int;
    fn FPDFAnnot_SetAP(annot: FPDF_ANNOTATION, mode: c_int, value: FPDF_WIDESTRING) -> FPDF_BOOL;
    fn FPDFAnnot_GetFlags(annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_SetFlags(annot: FPDF_ANNOTATION, flags: c_int) -> FPDF_BOOL;
    fn FPDFAnnot_AppendObject(annot: FPDF_ANNOTATION, obj: FPDF_PAGEOBJECT) -> FPDF_BOOL;
    fn FPDFAnnot_GetObjectCount(annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_GetLink(annot: FPDF_ANNOTATION) -> FPDF_LINK;

    fn FPDFDOC_InitFormFillEnvironment(doc: FPDF_DOCUMENT, info: *mut FPDF_FORMFILLINFO) -> FPDF_FORMHANDLE;
    fn FPDFDOC_ExitFormFillEnvironment(form: FPDF_FORMHANDLE);
    fn FORM_OnAfterLoadPage(page: FPDF_PAGE, form: FPDF_FORMHANDLE);
    fn FORM_OnBeforeClosePage(page: FPDF_PAGE, form: FPDF_FORMHANDLE);
    fn FORM_OnLButtonDown(form: FPDF_FORMHANDLE, page: FPDF_PAGE, modifier: c_int, x: f64, y: f64) -> FPDF_BOOL;
    fn FORM_OnLButtonUp(form: FPDF_FORMHANDLE, page: FPDF_PAGE, modifier: c_int, x: f64, y: f64) -> FPDF_BOOL;
    fn FORM_SetFocusedAnnot(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> FPDF_BOOL;
    fn FORM_ForceToKillFocus(form: FPDF_FORMHANDLE) -> FPDF_BOOL;
    fn FORM_SelectAllText(form: FPDF_FORMHANDLE, page: FPDF_PAGE) -> FPDF_BOOL;
    fn FORM_ReplaceSelection(form: FPDF_FORMHANDLE, page: FPDF_PAGE, text: FPDF_WIDESTRING);
    fn FORM_SetIndexSelected(form: FPDF_FORMHANDLE, page: FPDF_PAGE, index: c_int, selected: FPDF_BOOL) -> FPDF_BOOL;
    fn FPDF_SetFormFieldHighlightColor(form: FPDF_FORMHANDLE, field_type: c_int, color: c_ulong);
    fn FPDF_SetFormFieldHighlightAlpha(form: FPDF_FORMHANDLE, alpha: u8);
    fn FPDFAnnot_GetFormFieldType(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_GetFormFieldFlags(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_GetFormFieldName(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_GetFormFieldAlternateName(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_GetFormFieldValue(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_GetFormFieldExportValue(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_GetOptionCount(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_GetOptionLabel(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, index: c_int, buffer: *mut u16, len: c_ulong) -> c_ulong;
    fn FPDFAnnot_IsOptionSelected(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, index: c_int) -> FPDF_BOOL;
    fn FPDFAnnot_IsChecked(form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> FPDF_BOOL;

    fn FPDF_GetSignatureCount(doc: FPDF_DOCUMENT) -> c_int;
    fn FPDF_GetSignatureObject(doc: FPDF_DOCUMENT, index: c_int) -> FPDF_SIGNATURE;
    fn FPDFSignatureObj_GetContents(sig: FPDF_SIGNATURE, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDFSignatureObj_GetByteRange(sig: FPDF_SIGNATURE, buffer: *mut c_int, len: c_ulong) -> c_ulong;
    fn FPDFSignatureObj_GetSubFilter(sig: FPDF_SIGNATURE, buffer: *mut c_char, len: c_ulong) -> c_ulong;
    fn FPDFSignatureObj_GetReason(sig: FPDF_SIGNATURE, buffer: *mut c_void, len: c_ulong) -> c_ulong;
    fn FPDFSignatureObj_GetTime(sig: FPDF_SIGNATURE, buffer: *mut c_char, len: c_ulong) -> c_ulong;
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// The bound library, loaded on first use.
pub fn api() -> Result<&'static Api, String> {
    API.get_or_init(super::loader::load).as_ref().map_err(|e| e.clone())
}

/// Binds the functions of an already loaded pdfium.dll and initialises it.
///
/// SAFETY: `lib` must be pdfium.dll and must never be unloaded.
pub(super) unsafe fn bind(lib: windows::Win32::Foundation::HMODULE) -> Result<Api, String> {
    let api = Api::load(lib)?;
    let config = FPDF_LIBRARY_CONFIG {
        version: 2,
        m_pUserFontPaths: std::ptr::null(),
        m_pIsolate: std::ptr::null_mut(),
        m_v8EmbedderSlot: 0,
        m_pPlatform: std::ptr::null_mut(),
        m_RendererType: 0,
    };
    (api.FPDF_InitLibraryWithConfig)(&config);
    Ok(api)
}
