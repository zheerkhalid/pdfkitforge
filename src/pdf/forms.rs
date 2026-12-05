//! Filling AcroForm fields and flattening forms into page content.

use crate::pdfium::{Document, Field};

/// All fields of the document (the form environment is started if needed).
pub fn fields(doc: &mut Document) -> Vec<Field> {
    doc.init_forms();
    let mut out = Vec::new();
    for p in 0..doc.page_count() {
        if let Ok(page) = doc.page(p) {
            out.extend(page.fields());
        }
    }
    out
}

pub fn set_text(doc: &mut Document, page: usize, annot: usize, value: &str) -> Result<(), String> {
    doc.init_forms();
    let mut p = doc.page(page)?;
    p.set_field_text(annot, value)
}

pub fn toggle(doc: &mut Document, page: usize, annot: usize) -> Result<(), String> {
    doc.init_forms();
    let mut p = doc.page(page)?;
    p.click_field(annot)
}

pub fn choose(doc: &mut Document, page: usize, annot: usize, option: usize) -> Result<(), String> {
    doc.init_forms();
    let mut p = doc.page(page)?;
    p.select_option(annot, option)
}

/// Turns fields and annotations on the given pages into ordinary content.
/// Returns how many pages had something to flatten.
pub fn flatten(doc: &mut Document, pages: &[usize]) -> Result<usize, String> {
    doc.init_forms();
    let mut n = 0;
    for &p in pages {
        let mut page = doc.page(p)?;
        if page.flatten(true)? {
            n += 1;
        }
    }
    Ok(n)
}

/// Field values as "name<TAB>value" lines (for copying or a quick export).
pub fn export_tsv(fields: &[Field]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::from("Field\tValue\r\n");
    for f in fields {
        if !seen.insert(f.name.clone()) {
            continue;
        }
        let v = match f.kind {
            crate::pdfium::FieldKind::CheckBox => (if f.checked { "Yes" } else { "No" }).to_string(),
            _ => f.value.clone(),
        };
        out.push_str(&format!("{}\t{}\r\n", f.name, v.replace(['\t', '\r', '\n'], " ")));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pdf::testutil::all_text;
    use crate::pdfium::{lock, FieldKind};

    /// A small AcroForm: a text field, a check box, a combo box and a
    /// multi-line field.
    pub fn form_pdf() -> Vec<u8> {
        crate::demo::form_pdf_bytes("Application form", &["Full name", "Notes"])
    }

    #[test]
    fn fill_and_flatten() {
        let _g = lock();
        let mut doc = Document::open(form_pdf(), "").unwrap();
        let fs = fields(&mut doc);
        let name = fs.iter().find(|f| f.name == "full_name").expect("text field");
        assert_eq!(name.kind, FieldKind::Text);
        let agree = fs.iter().find(|f| f.name == "agree").expect("check box");
        assert_eq!(agree.kind, FieldKind::CheckBox);
        assert!(!agree.checked);
        let country = fs.iter().find(|f| f.name == "country").expect("combo");
        assert_eq!(country.options.len(), 3);

        set_text(&mut doc, name.page, name.annot, "ژیر خالید").unwrap();
        toggle(&mut doc, agree.page, agree.annot).unwrap();
        choose(&mut doc, country.page, country.annot, 1).unwrap();
        let fs = fields(&mut doc);
        assert_eq!(fs.iter().find(|f| f.name == "full_name").unwrap().value, "ژیر خالید");
        assert!(fs.iter().find(|f| f.name == "agree").unwrap().checked);
        assert_eq!(fs.iter().find(|f| f.name == "country").unwrap().value, "Germany");
        assert!(export_tsv(&fs).contains("agree\tYes"));

        // Values survive saving.
        let bytes = doc.save(false).unwrap();
        drop(doc);
        let mut doc = Document::open(bytes, "").unwrap();
        let fs = fields(&mut doc);
        assert_eq!(fs.iter().find(|f| f.name == "full_name").unwrap().value, "ژیر خالید");

        // Flattening removes the fields and keeps the text.
        let n = flatten(&mut doc, &[0]).unwrap();
        assert_eq!(n, 1);
        let bytes = doc.save(false).unwrap();
        drop(doc);
        let mut doc = Document::open(bytes.clone(), "").unwrap();
        assert!(fields(&mut doc).is_empty());
        assert!(all_text(&bytes).contains("Germany"));
    }
}
