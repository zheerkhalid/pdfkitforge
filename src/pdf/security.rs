//! Passwords and permissions: AES-256 encryption (PDF 2.0, revision 6), and
//! removing a password from a file the user can open.

use super::lowlevel;
use crate::pdfium::Document;
use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{EncryptionState, EncryptionVersion, Permissions};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What people who open the file without the owner password may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Allow {
    pub print: bool,
    pub print_high_quality: bool,
    pub copy: bool,
    pub edit: bool,
    pub annotate: bool,
    pub fill_forms: bool,
    pub assemble: bool,
}

impl Default for Allow {
    fn default() -> Self {
        Allow {
            print: true,
            print_high_quality: true,
            copy: true,
            edit: true,
            annotate: true,
            fill_forms: true,
            assemble: true,
        }
    }
}

impl Allow {
    pub fn everything(&self) -> bool {
        *self == Allow::default()
    }

    fn bits(&self) -> Permissions {
        let mut p = Permissions::COPYABLE_FOR_ACCESSIBILITY;
        if self.print {
            p |= Permissions::PRINTABLE;
        }
        if self.print && self.print_high_quality {
            p |= Permissions::PRINTABLE_IN_HIGH_QUALITY;
        }
        if self.copy {
            p |= Permissions::COPYABLE;
        }
        if self.edit {
            p |= Permissions::MODIFIABLE;
        }
        if self.annotate {
            p |= Permissions::ANNOTABLE;
        }
        if self.fill_forms {
            p |= Permissions::FILLABLE;
        }
        if self.assemble {
            p |= Permissions::ASSEMBLABLE;
        }
        p
    }

    /// Reads permission bits as reported by PDFium.
    pub fn from_bits(bits: u32) -> Allow {
        Allow {
            print: bits & (1 << 2) != 0,
            print_high_quality: bits & (1 << 11) != 0,
            copy: bits & (1 << 4) != 0,
            edit: bits & (1 << 3) != 0,
            annotate: bits & (1 << 5) != 0,
            fill_forms: bits & (1 << 8) != 0,
            assemble: bits & (1 << 10) != 0,
        }
    }
}

fn random_bytes(n: usize) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut buf = vec![0u8; n];
    // SAFETY: the buffer is valid for its length.
    let st = unsafe { BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if st.is_err() {
        // Fall back to time-seeded mixing (never expected on Windows).
        let mut x = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        for b in buf.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
    }
    buf
}

/// Encrypts unencrypted PDF bytes with AES-256. `user` opens the file
/// (empty: anyone can open it, the permissions still apply); `owner` lifts
/// the restrictions (a random one is made when empty).
pub fn protect(bytes: &[u8], user: &str, owner: &str, allow: Allow) -> Result<Vec<u8>, String> {
    if user.is_empty() && allow.everything() {
        return Err("Set a password to open the file, or restrict something.".into());
    }
    let owner_pw = if owner.is_empty() {
        if user.is_empty() {
            // Nobody should be able to lift the restrictions without asking.
            random_bytes(16).iter().map(|b| format!("{b:02x}")).collect::<String>()
        } else {
            user.to_string()
        }
    } else {
        owner.to_string()
    };
    super::guarded("Encrypting", || {
        let mut doc = lowlevel::load(bytes)?;
        // Encryption needs a file identifier.
        if doc.trailer.get(b"ID").is_err() {
            let id = random_bytes(16);
            doc.trailer.set(
                "ID",
                lopdf::Object::Array(vec![
                    lopdf::Object::String(id.clone(), lopdf::StringFormat::Hexadecimal),
                    lopdf::Object::String(id, lopdf::StringFormat::Hexadecimal),
                ]),
            );
        }
        let key = random_bytes(32);
        let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let mut filters = BTreeMap::new();
        filters.insert(b"StdCF".to_vec(), filter);
        let version = EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters,
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: &owner_pw,
            user_password: user,
            permissions: allow.bits(),
        };
        let state = EncryptionState::try_from(version).map_err(|e| format!("Encryption failed ({e})."))?;
        doc.encrypt(&state).map_err(|e| format!("Encryption failed ({e})."))?;
        // Key lengths as Acrobat writes them (PDFium needs them for AESV3).
        if let Ok(id) = doc.trailer.get(b"Encrypt").and_then(|o| o.as_reference()) {
            if let Ok(d) = doc.get_dictionary_mut(id) {
                d.set("Length", lopdf::Object::Integer(256));
                // lopdf 0.36 stores the Perms block unencrypted (it encrypts a
                // temporary copy); readers check it, so encrypt it here
                // (AES-256-ECB with the file key, ISO 32000-2 algorithm 10).
                if let Ok(lopdf::Object::String(perms, _)) = d.get_mut(b"Perms") {
                    if perms.len() == 16 && &perms[9..12] == b"adb" {
                        use aes::cipher::{BlockEncrypt, KeyInit};
                        let cipher = aes::Aes256::new_from_slice(&key).map_err(|e| e.to_string())?;
                        let mut block = aes::Block::clone_from_slice(perms);
                        cipher.encrypt_block(&mut block);
                        perms.copy_from_slice(&block);
                    }
                }
                if let Ok(lopdf::Object::Dictionary(cf)) = d.get_mut(b"CF") {
                    if let Ok(lopdf::Object::Dictionary(std)) = cf.get_mut(b"StdCF") {
                        std.set("Length", lopdf::Object::Integer(32));
                        std.set("AuthEvent", lopdf::Object::Name(b"DocOpen".to_vec()));
                    }
                }
            }
        }
        // Encrypted strings are binary: written as literals, a carriage return
        // inside them would be read back as a line feed. Hex is always exact.
        for obj in doc.objects.values_mut() {
            hex_strings(obj);
        }
        for (_, v) in doc.trailer.iter_mut() {
            hex_strings(v);
        }
        lowlevel::save(&mut doc)
    })
}

fn hex_strings(obj: &mut lopdf::Object) {
    match obj {
        lopdf::Object::String(_, fmt) => *fmt = lopdf::StringFormat::Hexadecimal,
        lopdf::Object::Array(a) => a.iter_mut().for_each(hex_strings),
        lopdf::Object::Dictionary(d) => d.iter_mut().for_each(|(_, v)| hex_strings(v)),
        lopdf::Object::Stream(s) => s.dict.iter_mut().for_each(|(_, v)| hex_strings(v)),
        _ => {}
    }
}

/// Opens a protected file with its password and writes it without any
/// password or restrictions.
pub fn unprotect(bytes: Vec<u8>, password: &str) -> Result<Vec<u8>, String> {
    let doc = Document::open(bytes, password).map_err(|e| e.to_string())?;
    if !doc.is_encrypted() {
        return Err("This file has no password.".into());
    }
    doc.save(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::{all_text, text_pdf};
    use crate::pdfium::{lock, OpenError};

    #[test]
    fn aes256_round_trip_and_permissions() {
        let _g = lock();
        let plain = text_pdf(&[&["Top secret plan"], &["Page two"]]);
        let locked = protect(&plain, "open sesame", "owner-pw", Allow { print: false, copy: false, ..Default::default() }).unwrap();
        // The text is not readable in the file.
        assert!(!locked.windows(10).any(|w| w == b"Top secret"));
        assert!(String::from_utf8_lossy(&locked).contains("/V 5"));
        // Wrong or missing password fails, the right one works.
        assert!(matches!(Document::open(locked.clone(), ""), Err(OpenError::Password)));
        assert!(matches!(Document::open(locked.clone(), "nope"), Err(OpenError::Password)));
        let doc = Document::open(locked.clone(), "open sesame").unwrap();
        assert_eq!(doc.security_revision(), 6);
        let allow = Allow::from_bits(doc.permissions());
        assert!(!allow.print && !allow.copy && allow.annotate);
        assert!(crate::pdf::testutil::page_text(&doc, 0).contains("Top secret plan"));
        drop(doc);
        // Kurdish passwords work too.
        let ku = protect(&plain, "وشەی نهێنی", "", Allow::default()).unwrap();
        assert!(Document::open(ku.clone(), "وشەی نهێنی").is_ok());
        // Removing the password.
        let open = unprotect(locked, "open sesame").unwrap();
        let doc = Document::open(open.clone(), "").unwrap();
        assert!(!doc.is_encrypted());
        assert!(all_text(&open).contains("Page two"));
        assert!(unprotect(open, "").is_err());
    }

    #[test]
    fn restrictions_without_open_password() {
        let _g = lock();
        let plain = text_pdf(&[&["Hello"]]);
        assert!(protect(&plain, "", "", Allow::default()).is_err());
        let r = protect(&plain, "", "", Allow { edit: false, ..Default::default() }).unwrap();
        let doc = Document::open(r, "").unwrap();
        assert!(doc.is_encrypted());
        assert!(!Allow::from_bits(doc.permissions()).edit);
    }
}
