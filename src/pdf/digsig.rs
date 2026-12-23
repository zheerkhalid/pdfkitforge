//! Digital signatures (PAdES baseline B: CMS with ETSI.CAdES.detached) made
//! with a certificate from the Windows certificate store or a .pfx/.p12 file,
//! and checking the signatures in a file.
//!
//! The signature is added as an incremental update, so the bytes that were
//! there before stay exactly as they were. Signing uses Windows' own crypto
//! (CryptSignMessage): the private key never leaves Windows, and a .pfx is
//! opened in memory only (it is not added to the certificate store).
//!
//! Not included: time stamps from a time-stamp server (PAdES B-T) and
//! long-term validation data (B-LT/B-LTA).

use super::lowlevel;
use crate::pdfium::{Document, PdfRect};
use lopdf::{Dictionary, Object, ObjectId};
use sha2::{Digest, Sha256};
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Cryptography::*;

const ENCODING: u32 = X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0;
/// Room for the signature (bytes): the CMS with the certificate chain.
const SIG_SPACE: usize = 16384;
const OID_SHA256: &[u8] = b"2.16.840.1.101.3.4.2.1\0";
const OID_SIGNING_CERT_V2: &[u8] = b"1.2.840.113549.1.9.16.2.47\0";
/// DER of the signing-time attribute OID (1.2.840.113549.1.9.5).
pub const SIGNING_TIME_OID_DER: [u8; 11] = [0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x05];

/// A certificate in the user's store that can sign.
#[derive(Clone, Debug, PartialEq)]
pub struct CertInfo {
    pub name: String,
    pub issuer: String,
    /// SHA-1 thumbprint, hex.
    pub thumbprint: String,
    /// yyyy-mm-dd
    pub expires: String,
}

fn cert_name(c: *const CERT_CONTEXT, issuer: bool) -> String {
    // SAFETY: c is a valid certificate context.
    unsafe {
        let flags = if issuer { CERT_NAME_ISSUER_FLAG } else { 0 };
        let n = CertGetNameStringW(c, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, None, None);
        let mut buf = vec![0u16; n as usize];
        CertGetNameStringW(c, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, None, Some(&mut buf));
        String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string()
    }
}

fn prop(c: *const CERT_CONTEXT, id: u32) -> Option<Vec<u8>> {
    // SAFETY: two-call pattern on a valid context.
    unsafe {
        let mut n = 0u32;
        CertGetCertificateContextProperty(c, id, None, &mut n).ok()?;
        let mut buf = vec![0u8; n as usize];
        CertGetCertificateContextProperty(c, id, Some(buf.as_mut_ptr() as *mut _), &mut n).ok()?;
        buf.truncate(n as usize);
        Some(buf)
    }
}

fn has_key(c: *const CERT_CONTEXT) -> bool {
    prop(c, CERT_KEY_PROV_INFO_PROP_ID).is_some() || prop(c, CERT_NCRYPT_KEY_HANDLE_PROP_ID).is_some() || prop(c, CERT_KEY_CONTEXT_PROP_ID).is_some()
}

fn filetime_date(f: FILETIME) -> String {
    let mut st = windows::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: plain conversion.
    unsafe {
        let _ = windows::Win32::System::Time::FileTimeToSystemTime(&f, &mut st);
    }
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn now_ft() -> u64 {
    // SAFETY: plain system call.
    ft(unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() })
}

fn info_of(c: *const CERT_CONTEXT) -> CertInfo {
    let thumb = prop(c, CERT_HASH_PROP_ID).unwrap_or_default();
    // SAFETY: valid context with cert info.
    let not_after = unsafe { (*(*c).pCertInfo).NotAfter };
    CertInfo {
        name: cert_name(c, false),
        issuer: cert_name(c, true),
        thumbprint: thumb.iter().map(|b| format!("{b:02X}")).collect(),
        expires: filetime_date(not_after),
    }
}

/// Certificates in the current user's personal store that have a private
/// key and have not expired. The store is only read.
pub fn store_certificates() -> Vec<CertInfo> {
    let mut out = Vec::new();
    // SAFETY: enumerate a read-only system store; contexts are freed by the
    // enumeration and the store is closed.
    unsafe {
        let Ok(store) = CertOpenSystemStoreW(HCRYPTPROV_LEGACY::default(), windows::core::w!("MY")) else { return out };
        let now = now_ft();
        let mut prev: *mut CERT_CONTEXT = std::ptr::null_mut();
        loop {
            prev = CertEnumCertificatesInStore(store, (!prev.is_null()).then_some(prev as *const _));
            if prev.is_null() {
                break;
            }
            let info = &*(*prev).pCertInfo;
            if ft(info.NotAfter) < now || !has_key(prev) {
                continue;
            }
            out.push(info_of(prev));
        }
        let _ = CertCloseStore(store, 0);
    }
    out
}

/// A certificate with its private key, ready to sign.
pub struct Signer {
    store: HCERTSTORE,
    cert: *const CERT_CONTEXT,
    pub info: CertInfo,
}

// SAFETY: the handles are used from one thread at a time (the engine thread).
unsafe impl Send for Signer {}

impl Drop for Signer {
    fn drop(&mut self) {
        // SAFETY: both were obtained by this struct and are released once.
        unsafe {
            let _ = CertFreeCertificateContext(Some(self.cert));
            let _ = CertCloseStore(self.store, 0);
        }
    }
}

impl Signer {
    /// Opens a .pfx/.p12 in memory (nothing is added to the store).
    pub fn from_pfx(bytes: &[u8], password: &str) -> Result<Signer, String> {
        let blob = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
        let pw = crate::pdfium::wide(password);
        // SAFETY: blob points into `bytes` for the duration of the call.
        unsafe {
            if !PFXIsPFXBlob(&blob).as_bool() {
                return Err("This is not a .pfx / .p12 certificate file.".into());
            }
            let store = PFXImportCertStore(&blob, PCWSTR(pw.as_ptr()), PKCS12_NO_PERSIST_KEY | PKCS12_ALWAYS_CNG_KSP)
                .map_err(|_| "The certificate could not be opened. Check the password.".to_string())?;
            let mut prev: *mut CERT_CONTEXT = std::ptr::null_mut();
            let mut found: *mut CERT_CONTEXT = std::ptr::null_mut();
            loop {
                prev = CertEnumCertificatesInStore(store, (!prev.is_null()).then_some(prev as *const _));
                if prev.is_null() {
                    break;
                }
                if has_key(prev) {
                    found = CertDuplicateCertificateContext(Some(prev));
                }
            }
            if found.is_null() {
                let _ = CertCloseStore(store, 0);
                return Err("The file has no private key, so it cannot sign.".into());
            }
            Ok(Signer { store, cert: found, info: info_of(found) })
        }
    }

    /// A certificate from the personal store, by thumbprint.
    pub fn from_store(thumbprint: &str) -> Result<Signer, String> {
        // SAFETY: as in store_certificates; the matching context is duplicated
        // and the store stays open while the signer lives.
        unsafe {
            let store = CertOpenSystemStoreW(HCRYPTPROV_LEGACY::default(), windows::core::w!("MY"))
                .map_err(|e| format!("The certificate store could not be opened: {e}"))?;
            let mut prev: *mut CERT_CONTEXT = std::ptr::null_mut();
            loop {
                prev = CertEnumCertificatesInStore(store, (!prev.is_null()).then_some(prev as *const _));
                if prev.is_null() {
                    break;
                }
                let info = info_of(prev);
                if info.thumbprint.eq_ignore_ascii_case(thumbprint) {
                    let c = CertDuplicateCertificateContext(Some(prev));
                    let _ = CertFreeCertificateContext(Some(prev));
                    return Ok(Signer { store, cert: c, info });
                }
            }
            let _ = CertCloseStore(store, 0);
            Err("The certificate is no longer in the store.".into())
        }
    }

    fn der(&self) -> &[u8] {
        // SAFETY: valid context for the lifetime of self.
        unsafe { std::slice::from_raw_parts((*self.cert).pbCertEncoded, (*self.cert).cbCertEncoded as usize) }
    }

    /// A detached CMS signature (CAdES: signing-certificate-v2, no
    /// signing-time) over the given parts.
    pub fn sign_parts(&self, parts: &[&[u8]]) -> Result<Vec<u8>, String> {
        // SigningCertificateV2 ::= SEQ { SEQ OF ESSCertIDv2 { certHash } }
        // (hashAlgorithm defaults to SHA-256).
        let hash = Sha256::digest(self.der());
        let mut attr_val = vec![0x30, 0x26, 0x30, 0x24, 0x30, 0x22, 0x04, 0x20];
        attr_val.extend_from_slice(&hash);
        let mut blob = CRYPT_INTEGER_BLOB { cbData: attr_val.len() as u32, pbData: attr_val.as_mut_ptr() };
        let mut attr = CRYPT_ATTRIBUTE { pszObjId: windows::core::PSTR(OID_SIGNING_CERT_V2.as_ptr() as *mut u8), cValue: 1, rgValue: &mut blob };
        let mut cert_blob = CRYPT_INTEGER_BLOB { cbData: self.der().len() as u32, pbData: self.der().as_ptr() as *mut u8 };
        // SAFETY: the key handle is released below; all structures point to
        // locals that outlive the message; the message handle is closed.
        unsafe {
            let mut key = HCRYPTPROV_OR_NCRYPT_KEY_HANDLE::default();
            let mut spec = CERT_KEY_SPEC::default();
            let mut free = windows::Win32::Foundation::BOOL(0);
            // Keys opened from a .pfx in memory sit on the certificate as a
            // CNG handle; store keys are acquired the usual way.
            match prop(self.cert, CERT_NCRYPT_KEY_HANDLE_PROP_ID) {
                Some(h) if h.len() == 8 => {
                    key = HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(usize::from_le_bytes(h[..8].try_into().unwrap()));
                    spec = CERT_NCRYPT_KEY_SPEC;
                }
                _ => {
                    CryptAcquireCertificatePrivateKey(
                        self.cert,
                        CRYPT_ACQUIRE_PREFER_NCRYPT_KEY_FLAG,
                        None,
                        &mut key,
                        Some(&mut spec),
                        Some(&mut free),
                    )
                    .map_err(|e| format!("The certificate's private key could not be used: {}", e.message()))?;
                }
            }
            let release = |key: HCRYPTPROV_OR_NCRYPT_KEY_HANDLE| {
                if free.as_bool() {
                    if spec == CERT_NCRYPT_KEY_SPEC {
                        let _ = NCryptFreeObject(NCRYPT_HANDLE(key.0));
                    } else {
                        let _ = CryptReleaseContext(key.0, 0);
                    }
                }
            };
            let mut signer = CMSG_SIGNER_ENCODE_INFO {
                cbSize: std::mem::size_of::<CMSG_SIGNER_ENCODE_INFO>() as u32,
                pCertInfo: (*self.cert).pCertInfo,
                dwKeySpec: spec.0,
                HashAlgorithm: CRYPT_ALGORITHM_IDENTIFIER { pszObjId: windows::core::PSTR(OID_SHA256.as_ptr() as *mut u8), ..Default::default() },
                cAuthAttr: 1,
                rgAuthAttr: &mut attr,
                ..Default::default()
            };
            if spec == CERT_NCRYPT_KEY_SPEC {
                signer.Anonymous.hNCryptKey = NCRYPT_KEY_HANDLE(key.0);
            } else {
                signer.Anonymous.hCryptProv = key.0;
            }
            let info = CMSG_SIGNED_ENCODE_INFO {
                cbSize: std::mem::size_of::<CMSG_SIGNED_ENCODE_INFO>() as u32,
                cSigners: 1,
                rgSigners: &mut signer,
                cCertEncoded: 1,
                rgCertEncoded: &mut cert_blob,
                ..Default::default()
            };
            let msg = CryptMsgOpenToEncode(ENCODING, CMSG_DETACHED_FLAG, CMSG_SIGNED, &info as *const _ as *const _, PCSTR::null(), None);
            if msg.is_null() {
                release(key);
                return Err(format!("Signing failed: {}", windows::core::Error::from_win32().message()));
            }
            let mut result = Ok(());
            for (i, part) in parts.iter().enumerate() {
                result = CryptMsgUpdate(msg, Some(part), i + 1 == parts.len());
                if result.is_err() {
                    break;
                }
            }
            let mut out = Vec::new();
            if result.is_ok() {
                let mut n = 0u32;
                result = CryptMsgGetParam(msg, CMSG_CONTENT_PARAM, 0, None, &mut n);
                if result.is_ok() {
                    out = vec![0u8; n as usize];
                    result = CryptMsgGetParam(msg, CMSG_CONTENT_PARAM, 0, Some(out.as_mut_ptr() as *mut _), &mut n);
                    out.truncate(n as usize);
                }
            }
            let _ = CryptMsgClose(Some(msg));
            release(key);
            result.map_err(|e| format!("Signing failed: {}", e.message()))?;
            Ok(out)
        }
    }
}

/// How the signature looks and what it says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignOptions {
    /// Page and box for a visible signature; None for an invisible one.
    pub place: Option<(usize, PdfRect)>,
    pub reason: String,
    pub location: String,
    pub contact: String,
}

fn pdf_text(s: &str) -> Object {
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), lopdf::StringFormat::Literal)
    } else {
        let mut b = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(b, lopdf::StringFormat::Hexadecimal)
    }
}

fn obj_bytes(o: &Object) -> Vec<u8> {
    let mut v = Vec::new();
    let _ = lowlevel::write_obj(&mut v, o);
    v
}

/// Finds the offset after the last `startxref`.
fn last_startxref(bytes: &[u8]) -> Option<usize> {
    let tail_start = bytes.len().saturating_sub(2048);
    let tail = &bytes[tail_start..];
    let pos = tail.windows(9).rposition(|w| w == b"startxref")?;
    let rest = &tail[pos + 9..];
    let s: String = rest.iter().map(|&b| b as char).skip_while(|c| c.is_whitespace()).take_while(|c| c.is_ascii_digit()).collect();
    s.parse().ok()
}

fn appearance(w: f32, h: f32, opts: &SignOptions, signer: &str, date: &str) -> String {
    use super::textdraw::{layout, to_content, Align, Style};
    let mut s = String::from("q 0.98 0.96 0.96 rg 0.90 0.22 0.27 RG 1 w 0.5 0.5 ");
    s.push_str(&format!("{:.2} {:.2} re B Q\n", w - 1.0, h - 1.0));
    let mut text = format!("Digitally signed by {signer}\nDate: {date}");
    if !opts.reason.trim().is_empty() {
        text.push_str(&format!("\nReason: {}", opts.reason.trim()));
    }
    if !opts.location.trim().is_empty() {
        text.push_str(&format!("\nLocation: {}", opts.location.trim()));
    }
    let mut size = 10.0f32;
    let mut o = layout(&text, size, Style::Regular, Align::Auto);
    if o.width > 0.0 && o.height > 0.0 {
        let k = ((w - 10.0) / o.width).min((h - 8.0) / o.height).min(1.6);
        size *= k.max(0.2);
        o = layout(&text, size, Style::Regular, Align::Auto);
    }
    s.push_str("q 0.11 0.21 0.34 rg\n");
    s.push_str(&to_content(&o.segs, [1.0, 0.0, 0.0, 1.0, 5.0, h - (h - o.height) / 2.0]));
    s.push_str("Q\n");
    s
}

/// Signs `bytes` (an unencrypted PDF) and returns the signed file.
pub fn sign(bytes: &[u8], signer: &Signer, opts: &SignOptions) -> Result<Vec<u8>, String> {
    let doc = lowlevel::load(bytes)?;
    if doc.trailer.get(b"Encrypt").is_ok() {
        return Err("Remove the password before signing.".into());
    }
    let prev = last_startxref(bytes).ok_or("The file's cross-reference data could not be found.")?;
    let classic = bytes.get(prev..prev + 4) == Some(b"xref");
    let root_id = doc.trailer.get(b"Root").and_then(|o| o.as_reference()).map_err(|_| "The file has no catalog.")?;
    let pages = doc.get_pages();
    let (page_no, rect) = match opts.place {
        Some((p, r)) => (p, r),
        None => (0, PdfRect::new(0.0, 0.0, 0.0, 0.0)),
    };
    let page_id = *pages.get(&(page_no as u32 + 1)).ok_or("That page does not exist.")?;
    let size = doc.trailer.get(b"Size").and_then(|o| o.as_i64()).unwrap_or(0).max(doc.max_id as i64 + 1) as u32;
    let sig_id: ObjectId = (size, 0);
    let widget_id: ObjectId = (size + 1, 0);
    let ap_id: ObjectId = (size + 2, 0);
    let mut new_size = size + 2;
    let date = super::annot::pdf_date_now();
    let shown_date = {
        // SAFETY: plain system call.
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    };

    // Existing fields (for a unique name) and the form dictionary.
    let catalog = doc.get_dictionary(root_id).map_err(|_| "The file has no catalog.")?.clone();
    let (acro_id, mut acro): (Option<ObjectId>, Dictionary) = match catalog.get(b"AcroForm") {
        Ok(Object::Reference(id)) => (Some(*id), doc.get_dictionary(*id).cloned().unwrap_or_default()),
        Ok(Object::Dictionary(d)) => (None, d.clone()),
        _ => (None, Dictionary::new()),
    };
    let mut fields: Vec<Object> = match acro.get(b"Fields") {
        Ok(o) => doc.dereference(o).ok().and_then(|(_, o)| o.as_array().ok().cloned()).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let names: Vec<Vec<u8>> = fields
        .iter()
        .filter_map(|f| f.as_reference().ok())
        .filter_map(|id| doc.get_dictionary(id).ok())
        .filter_map(|d| d.get(b"T").ok().and_then(|t| t.as_str().ok()).map(|t| t.to_vec()))
        .collect();
    let mut n = 1;
    while names.contains(&format!("Signature{n}").into_bytes()) {
        n += 1;
    }
    fields.push(Object::Reference(widget_id));
    acro.set("Fields", Object::Array(fields));
    acro.set("SigFlags", Object::Integer(3));

    let mut page = doc.get_dictionary(page_id).map_err(|_| "The page could not be read.")?.clone();
    let mut annots: Vec<Object> = match page.get(b"Annots") {
        Ok(o) => doc.dereference(o).ok().and_then(|(_, o)| o.as_array().ok().cloned()).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    annots.push(Object::Reference(widget_id));
    page.set("Annots", Object::Array(annots));

    let mut widget = Dictionary::new();
    widget.set("Type", Object::Name(b"Annot".to_vec()));
    widget.set("Subtype", Object::Name(b"Widget".to_vec()));
    widget.set("FT", Object::Name(b"Sig".to_vec()));
    widget.set("T", Object::string_literal(format!("Signature{n}")));
    widget.set("V", Object::Reference(sig_id));
    widget.set("F", Object::Integer(132));
    widget.set("P", Object::Reference(page_id));
    widget.set("Rect", Object::Array(vec![rect.left.into(), rect.bottom.into(), rect.right.into(), rect.top.into()]));
    let visible = rect.width() > 1.0 && rect.height() > 1.0;
    let mut ap_stream = None;
    if visible {
        let content = appearance(rect.width(), rect.height(), opts, &signer.info.name, &shown_date);
        let mut d = Dictionary::new();
        d.set("Type", Object::Name(b"XObject".to_vec()));
        d.set("Subtype", Object::Name(b"Form".to_vec()));
        d.set("BBox", Object::Array(vec![0.into(), 0.into(), rect.width().into(), rect.height().into()]));
        d.set("Resources", Object::Dictionary(Dictionary::new()));
        ap_stream = Some(lopdf::Stream::new(d, content.into_bytes()));
        let mut ap = Dictionary::new();
        ap.set("N", Object::Reference(ap_id));
        widget.set("AP", Object::Dictionary(ap));
        new_size = size + 3;
    }

    // Assemble the update.
    let mut out = bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let mut offsets: Vec<(ObjectId, usize)> = Vec::new();
    let mut put = |out: &mut Vec<u8>, id: ObjectId, body: &[u8]| {
        offsets.push((id, out.len()));
        out.extend_from_slice(format!("{} {} obj\n", id.0, id.1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    // Signature dictionary with placeholders.
    let br_placeholder = format!("/ByteRange [0 {:10} {:10} {:10}]", "", "", "");
    let mut sig = format!("<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached {br_placeholder} /Contents <");
    let contents_rel = sig.len() - 1;
    sig.push_str(&"0".repeat(SIG_SPACE * 2));
    sig.push_str("> /M ");
    let mut tail = obj_bytes(&Object::string_literal(date.clone()));
    if !opts.reason.trim().is_empty() {
        tail.extend_from_slice(b" /Reason ");
        tail.extend(obj_bytes(&pdf_text(opts.reason.trim())));
    }
    if !opts.location.trim().is_empty() {
        tail.extend_from_slice(b" /Location ");
        tail.extend(obj_bytes(&pdf_text(opts.location.trim())));
    }
    if !opts.contact.trim().is_empty() {
        tail.extend_from_slice(b" /ContactInfo ");
        tail.extend(obj_bytes(&pdf_text(opts.contact.trim())));
    }
    tail.extend_from_slice(b" /Name ");
    tail.extend(obj_bytes(&pdf_text(&signer.info.name)));
    tail.extend_from_slice(b" >>");
    let mut sig_bytes = sig.into_bytes();
    sig_bytes.extend(tail);
    let sig_obj_start = out.len() + format!("{} 0 obj\n", sig_id.0).len();
    put(&mut out, sig_id, &sig_bytes);
    let contents_start = sig_obj_start + contents_rel;
    let contents_end = contents_start + SIG_SPACE * 2 + 2;
    let br_start = sig_obj_start + sig_bytes.windows(10).position(|w| w == b"/ByteRange").unwrap();

    put(&mut out, widget_id, &obj_bytes(&Object::Dictionary(widget)));
    if let Some(s) = ap_stream {
        put(&mut out, ap_id, &obj_bytes(&Object::Stream(s)));
    }
    put(&mut out, page_id, &obj_bytes(&Object::Dictionary(page)));
    match acro_id {
        Some(id) => put(&mut out, id, &obj_bytes(&Object::Dictionary(acro))),
        None => {
            let mut cat = catalog.clone();
            cat.set("AcroForm", Object::Dictionary(acro));
            put(&mut out, root_id, &obj_bytes(&Object::Dictionary(cat)));
        }
    }

    // Cross-reference section for the update.
    offsets.sort_by_key(|(id, _)| id.0);
    let mut trailer = Dictionary::new();
    trailer.set("Root", Object::Reference(root_id));
    for key in [&b"Info"[..], b"ID"] {
        if let Ok(v) = doc.trailer.get(key) {
            trailer.set(key.to_vec(), v.clone());
        }
    }
    trailer.set("Prev", Object::Integer(prev as i64));
    let xref_at = out.len();
    if classic {
        trailer.set("Size", Object::Integer(new_size as i64));
        out.extend_from_slice(b"xref\n");
        let mut i = 0;
        while i < offsets.len() {
            let mut j = i;
            while j + 1 < offsets.len() && offsets[j + 1].0 .0 == offsets[j].0 .0 + 1 {
                j += 1;
            }
            out.extend_from_slice(format!("{} {}\n", offsets[i].0 .0, j - i + 1).as_bytes());
            for (id, off) in &offsets[i..=j] {
                out.extend_from_slice(format!("{:010} {:05} n \n", off, id.1).as_bytes());
            }
            i = j + 1;
        }
        out.extend_from_slice(b"trailer\n");
        out.extend(obj_bytes(&Object::Dictionary(trailer)));
        out.push(b'\n');
    } else {
        let xref_id = new_size;
        offsets.push(((xref_id, 0), xref_at));
        let mut index = Vec::new();
        let mut data = Vec::new();
        for (id, off) in &offsets {
            index.push(Object::Integer(id.0 as i64));
            index.push(Object::Integer(1));
            data.push(1u8);
            data.extend_from_slice(&(*off as u32).to_be_bytes());
            data.extend_from_slice(&id.1.to_be_bytes());
        }
        trailer.set("Type", Object::Name(b"XRef".to_vec()));
        trailer.set("Size", Object::Integer(xref_id as i64 + 1));
        trailer.set("W", Object::Array(vec![1.into(), 4.into(), 2.into()]));
        trailer.set("Index", Object::Array(index));
        let s = lopdf::Stream::new(trailer, data);
        out.extend_from_slice(format!("{xref_id} 0 obj\n").as_bytes());
        out.extend(obj_bytes(&Object::Stream(s)));
        out.extend_from_slice(b"\nendobj\n");
    }
    out.extend_from_slice(format!("startxref\n{xref_at}\n%%EOF\n").as_bytes());

    // Fill in the byte range, then sign.
    let total = out.len();
    let br = format!("/ByteRange [0 {:<10} {:<10} {:<10}]", contents_start, contents_end, total - contents_end);
    debug_assert_eq!(br.len(), br_placeholder.len());
    out[br_start..br_start + br.len()].copy_from_slice(br.as_bytes());
    let cms = signer.sign_parts(&[&out[..contents_start], &out[contents_end..]])?;
    if cms.len() > SIG_SPACE {
        return Err("The certificate chain is too large for the signature space.".into());
    }
    let hex: String = cms.iter().map(|b| format!("{b:02X}")).collect();
    out[contents_start + 1..contents_start + 1 + hex.len()].copy_from_slice(hex.as_bytes());
    Ok(out)
}

/// The result of checking one signature.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    pub signer: String,
    pub issuer: String,
    pub time: String,
    pub reason: String,
    pub sub_filter: String,
    /// The signed bytes are unchanged and the signature matches them.
    pub intact: bool,
    /// The signature covers the whole file (nothing was added afterwards).
    pub covers_whole_file: bool,
    /// The certificate chains up to a root Windows trusts.
    pub trusted: bool,
    pub problem: String,
}

/// Length of a DER value at the start of `b` (signature contents are padded
/// with zeros).
fn der_len(b: &[u8]) -> Option<usize> {
    if b.len() < 2 || b[0] != 0x30 {
        return None;
    }
    let l = b[1] as usize;
    if l < 0x80 {
        return Some(2 + l);
    }
    let n = l & 0x7F;
    if n == 0 || n > 4 || b.len() < 2 + n {
        return None;
    }
    let mut v = 0usize;
    for &x in &b[2..2 + n] {
        v = (v << 8) | x as usize;
    }
    Some(2 + n + v)
}

fn chain_trusted(c: *const CERT_CONTEXT) -> bool {
    // SAFETY: valid context; the chain is freed.
    unsafe {
        let para = CERT_CHAIN_PARA { cbSize: std::mem::size_of::<CERT_CHAIN_PARA>() as u32, ..Default::default() };
        let mut chain: *mut CERT_CHAIN_CONTEXT = std::ptr::null_mut();
        if CertGetCertificateChain(HCERTCHAINENGINE::default(), c, None, HCERTSTORE::default(), &para, CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, None, &mut chain).is_err() || chain.is_null() {
            return false;
        }
        let ok = (*chain).TrustStatus.dwErrorStatus == CERT_TRUST_NO_ERROR;
        CertFreeCertificateChain(chain);
        ok
    }
}

/// Whether the bytes left out of the signed range are exactly the hex string
/// holding this signature's value. Without this check a forged byte range
/// could leave out any stretch that happens to start with `<` and end with
/// `>` (for example a changed page), and the rest would still verify.
fn gap_is_contents(gap: &[u8], contents: &[u8]) -> bool {
    if gap.len() < 2 || gap[0] != b'<' || gap[gap.len() - 1] != b'>' {
        return false;
    }
    let digits: Vec<u8> = gap[1..gap.len() - 1].iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    if digits.is_empty() || !digits.iter().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let val = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
    let mut decoded: Vec<u8> = digits.chunks(2).map(|p| (val(p[0]) << 4) | p.get(1).map(|&c| val(c)).unwrap_or(0)).collect();
    // Trailing zero padding may or may not be reported by the parser.
    let trim = |v: &mut Vec<u8>| {
        while v.last() == Some(&0) {
            v.pop();
        }
    };
    let mut want = contents.to_vec();
    trim(&mut decoded);
    trim(&mut want);
    !want.is_empty() && decoded == want
}

/// Checks every signature in the file. `doc` must be the opened `bytes`.
pub fn verify(doc: &Document, bytes: &[u8]) -> Vec<Check> {
    let mut out = Vec::new();
    for s in doc.signatures() {
        let mut c = Check { time: s.time.clone(), reason: s.reason.clone(), sub_filter: s.sub_filter.clone(), ..Default::default() };
        let br = &s.byte_range;
        let ok_range = br.len() == 4
            && br[0] == 0
            && br.iter().all(|&v| v >= 0)
            && br[1] < br[2]
            && (br[2] + br[3]) as usize <= bytes.len()
            && bytes.get(br[1] as usize) == Some(&b'<')
            && bytes.get(br[2] as usize - 1) == Some(&b'>')
            && gap_is_contents(&bytes[br[1] as usize..br[2] as usize], &s.contents);
        if !ok_range {
            c.problem = "The signature's byte range is damaged.".into();
            out.push(c);
            continue;
        }
        c.covers_whole_file = (br[2] + br[3]) as usize == bytes.len();
        let cms = match der_len(&s.contents) {
            Some(n) if n <= s.contents.len() => &s.contents[..n],
            _ => &s.contents[..],
        };
        let a = &bytes[..br[1] as usize];
        let b = &bytes[br[2] as usize..(br[2] + br[3]) as usize];
        let ptrs = [a.as_ptr(), b.as_ptr()];
        let lens = [a.len() as u32, b.len() as u32];
        let para = CRYPT_VERIFY_MESSAGE_PARA { cbSize: std::mem::size_of::<CRYPT_VERIFY_MESSAGE_PARA>() as u32, dwMsgAndCertEncodingType: ENCODING, ..Default::default() };
        let mut cert: *mut CERT_CONTEXT = std::ptr::null_mut();
        // SAFETY: pointers valid for the call; the returned cert is freed.
        let r = unsafe { CryptVerifyDetachedMessageSignature(&para, 0, cms, 2, ptrs.as_ptr(), lens.as_ptr(), Some(&mut cert)) };
        match r {
            Ok(()) => c.intact = true,
            Err(e) => c.problem = format!("The signature does not match the document ({}).", e.message().trim()),
        }
        if !cert.is_null() {
            c.signer = cert_name(cert, false);
            c.issuer = cert_name(cert, true);
            c.trusted = chain_trusted(cert);
            // SAFETY: returned by the verify call.
            unsafe {
                let _ = CertFreeCertificateContext(Some(cert));
            }
        }
        if s.sub_filter != "ETSI.CAdES.detached" && s.sub_filter != "adbe.pkcs7.detached" && c.problem.is_empty() && !c.intact {
            c.problem = format!("Signatures of type {} cannot be checked.", s.sub_filter);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, text_pdf};
    use crate::pdfium::lock;

    /// A throwaway self-signed certificate made for these tests only
    /// (CN=PDFKitForge Test Signer, password "test").
    const PFX: &[u8] = include_bytes!("testdata/test-signer.pfx");

    /// Saving a signed file, or adding to it, used to rewrite it from
    /// scratch and so to break the signatures of everybody before.
    #[test]
    fn opening_changing_and_saving_keeps_earlier_signatures() {
        use crate::engine::Store;
        let _g = lock();
        let signer = Signer::from_pfx(PFX, "test").unwrap();
        let plain = text_pdf(&[&["Contract text"], &["Page two"]]);
        let compact = lowlevel::write_compact(&mut lowlevel::load(&plain).unwrap()).unwrap();
        for input in [plain, compact, crate::demo::form_pdf_bytes("Form", &["Name", "Notes"])] {
            let signed = sign(&input, &signer, &SignOptions::default()).unwrap();
            let mut s = Store::default();
            let id = s.open(signed.clone(), "", None, "signed.pdf").unwrap();
            assert!(s.bytes(id).unwrap() == signed, "an unchanged file is saved as it was");
            s.edit(id, Some(&[0]), |d| crate::pdf::annot::add_note(&mut d.page(0)?, 100.0, 300.0, "Seen", [255, 200, 40, 255], "A")).unwrap();
            for round in 0..2 {
                let out = s.bytes(id).unwrap();
                assert!(out.starts_with(&signed), "round {round}");
                assert!(lowlevel::load(&out).is_ok());
                let c = check(&out);
                assert!(c.len() == 1 && c[0].intact && !c[0].covers_whole_file, "{c:?}");
                let d = Document::open(out, "").unwrap();
                assert!(crate::pdf::annot::list(&d.page(0).unwrap()).iter().any(|a| a.contents == "Seen"));
                // The same after taking the change back and doing it again.
                assert!(s.undo(id).unwrap());
                assert!(s.bytes(id).unwrap() == signed);
                assert!(s.redo(id).unwrap());
            }
            // Signing the changed document keeps the first signature too.
            let c = check(&sign(&s.bytes(id).unwrap(), &signer, &SignOptions::default()).unwrap());
            assert!(c.len() == 2 && c.iter().all(|c| c.intact), "{c:?}");
        }
    }

    fn check(bytes: &[u8]) -> Vec<Check> {
        let d = Document::open(bytes.to_vec(), "").unwrap();
        verify(&d, bytes)
    }

    #[test]
    fn sign_and_verify() {
        let signer = Signer::from_pfx(PFX, "test").unwrap();
        assert_eq!(signer.info.name, "PDFKitForge Test Signer");
        assert!(Signer::from_pfx(PFX, "wrong").is_err());
        assert!(Signer::from_pfx(b"not a pfx", "").is_err());

        let _g = lock();
        // Classic xref input.
        let input = text_pdf(&[&["Contract text"], &["Second page"]]);
        let opts = SignOptions { place: Some((1, PdfRect::new(300.0, 80.0, 540.0, 150.0))), reason: "Approved".into(), location: "هەولێر".into(), contact: String::new() };
        let signed = sign(&input, &signer, &opts).unwrap();
        assert!(signed.starts_with(&input), "incremental update keeps the original bytes");
        if let Ok(path) = std::env::var("PKF_DUMP_SIGNED") {
            std::fs::write(path, &signed).unwrap();
        }
        let checks = check(&signed);
        assert_eq!(checks.len(), 1);
        let c = &checks[0];
        assert!(c.intact, "{c:?}");
        assert!(c.covers_whole_file);
        assert!(!c.trusted, "a self-signed test certificate is not trusted");
        assert_eq!(c.signer, "PDFKitForge Test Signer");
        assert_eq!(c.sub_filter, "ETSI.CAdES.detached");
        assert_eq!(c.reason, "Approved");
        assert!(all_text(&signed).contains("Contract text"));
        // PAdES: no signing-time attribute in the CMS.
        let d = Document::open(signed.clone(), "").unwrap();
        let cms = d.signatures()[0].contents.clone();
        assert!(!cms.windows(SIGNING_TIME_OID_DER.len()).any(|w| w == SIGNING_TIME_OID_DER));
        // The visible appearance renders something on page 2.
        let p = d.page(1).unwrap();
        assert_eq!(p.annot_count(), 1);
        drop(p);
        drop(d);

        // Tampering is detected.
        let mut bad = signed.clone();
        let k = bad.windows(13).position(|w| w == b"Contract text").unwrap_or(200);
        bad[k] ^= 0x01;
        let c = check(&bad);
        assert!(c.is_empty() || !c[0].intact);

        // A second signature on top (and an xref-stream file) also works.
        let compact = {
            let mut l = lowlevel::load(&input).unwrap();
            lowlevel::write_compact(&mut l).unwrap()
        };
        let once = sign(&compact, &signer, &opts).unwrap();
        assert!(check(&once)[0].intact);
        let twice = sign(&once, &signer, &SignOptions::default()).unwrap();
        let checks = check(&twice);
        assert_eq!(checks.len(), 2, "{checks:?}");
        assert!(checks.iter().all(|c| c.intact), "{checks:?}");
        let again = sign(&signed, &signer, &SignOptions::default()).unwrap();
        let checks = check(&again);
        assert_eq!(checks.len(), 2);
        assert!(checks.iter().all(|c| c.intact));
        assert_eq!(checks.iter().filter(|c| c.covers_whole_file).count(), 1);
    }

    #[test]
    fn byte_range_gap_must_be_the_signature_value() {
        let sig = [0x30u8, 0x03, 0x02, 0x01, 0x05];
        assert!(gap_is_contents(b"<3003020105000000>", &sig));
        assert!(gap_is_contents(b"<30030201
05>", &sig));
        // Any other stretch that merely starts with < and ends with > is refused.
        assert!(!gap_is_contents(b"<< /Type /Page /Contents 9 0 R >>", &sig));
        assert!(!gap_is_contents(b"<<>>", &sig));
        assert!(!gap_is_contents(b"<FFFF>", &sig));
        assert!(!gap_is_contents(b"<>", &sig));
        assert!(!gap_is_contents(b"<3003020105>", &[]));
    }

    #[test]
    fn signature_wrapping_is_not_reported_intact() {
        let _g = lock();
        let signer = Signer::from_pfx(PFX, "test").unwrap();
        let input = text_pdf(&[&["Pay 100 dollars"]]);
        let signed = sign(&input, &signer, &SignOptions::default()).unwrap();
        assert!(check(&signed)[0].intact);
        // Signature wrapping: the signed bytes stay exactly as they were, but
        // the zero padding of the signature value is replaced with content
        // of the attacker's choosing (here a new dictionary entry).
        let d = Document::open(signed.clone(), "").unwrap();
        let s = &d.signatures()[0];
        let (a, b) = (s.byte_range[1] as usize, s.byte_range[2] as usize);
        let n = der_len(&s.contents).unwrap();
        let hex: String = s.contents[..n].iter().map(|b| format!("{b:02X}")).collect();
        drop(d);
        let head = format!("<{hex}> /Injected (");
        let tail = ") /Pad <00>";
        let fill = (b - a) - head.len() - tail.len();
        let gap = format!("{head}{}{tail}", "x".repeat(fill));
        assert_eq!(gap.len(), b - a);
        let mut forged = signed.clone();
        forged[a..b].copy_from_slice(gap.as_bytes());
        assert_ne!(forged, signed);
        let c = check(&forged);
        assert_eq!(c.len(), 1, "{c:?}");
        assert!(!c[0].intact, "a changed file must not be reported as intact: {c:?}");
        assert!(!c[0].problem.is_empty());
    }

    #[test]
    fn store_listing_does_not_fail() {
        // Only reads the store.
        let _ = store_certificates();
    }
}
