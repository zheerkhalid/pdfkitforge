//! Modal dialogs: passwords, notes, signatures, and the document tools
//! (watermark, header and footer, compress, security, hidden information,
//! convert, OCR, split, properties, digital signatures, redaction).

use super::app::{App, Tab};
use super::doc::Tool;
use super::theme::{pal, pal_ctx, semibold, Icon};
use super::{bidi, widgets};
use crate::engine::DocId;
use crate::pdf::{self, compress, digsig, lowlevel, security, stamp};
use crate::pdfium::PdfRect;
use crate::settings::SavedSignature;
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SigTab {
    Draw,
    Type,
    Picture,
}

pub struct SigDraft {
    pub tab: SigTab,
    /// Strokes in pad coordinates (0..1, y down).
    pub strokes: Vec<Vec<(f32, f32)>>,
    pub text: String,
    pub style: u8,
    pub color: [u8; 3],
    pub image: Option<PathBuf>,
    pub name: String,
}

pub struct DigSignDraft {
    pub certs: Vec<digsig::CertInfo>,
    pub use_file: bool,
    pub file: Option<PathBuf>,
    pub password: String,
    pub chosen: usize,
    pub reason: String,
    pub location: String,
    pub visible: bool,
    pub error: String,
}

pub enum Dialog {
    Password { path: PathBuf, pw: String, wrong: bool },
    ConfirmClose { id: DocId, name: String, quit: bool },
    Note { page: usize, at: (f32, f32), text: String },
    TextBox { page: usize, at: (f32, f32), text: String },
    AddText { page: usize, at: (f32, f32), text: String },
    EditAnnot { page: usize, index: usize, text: String },
    Crop { page: usize, area: PdfRect, all: bool },
    Choice { page: usize, annot: usize, name: String, options: Vec<String>, selected: Option<usize> },
    OpenLink(String),
    Signature(Box<SigDraft>),
    DigSign(Box<DigSignDraft>),
    RedactSearch { text: String, whole_word: bool },
    RedactApply { fill_black: bool },
    Watermark { wm: stamp::Watermark, pages: String, image_mode: bool },
    HeaderFooter { marks: stamp::Marks, pages: String },
    Compress { preset: compress::Preset, grayscale: bool, remove_meta: bool, checking: bool, result: Option<(u64, u64, usize)> },
    Security { user: String, owner: String, allow: security::Allow, show: bool },
    Privacy { report: Option<lowlevel::PrivacyReport>, scrub: lowlevel::Scrub },
    Convert { kind: usize, dpi: u32, quality: u8, pages: String },
    Ocr { lang: String, pages: String, skip_text: bool },
    Split { mode: usize, n: usize, ranges: String, size_mb: f32 },
    Properties { title: String, author: String, subject: String, keywords: String },
    NUp { per_sheet: usize },
    Flatten,
}

impl Dialog {
    pub fn password(path: PathBuf) -> Dialog {
        Dialog::Password { path, pw: String::new(), wrong: false }
    }

    pub fn new_signature() -> Dialog {
        Dialog::Signature(Box::new(SigDraft { tab: SigTab::Draw, strokes: Vec::new(), text: String::new(), style: 0, color: [20, 40, 110], image: None, name: String::new() }))
    }

    pub fn closable(&self) -> bool {
        !matches!(self, Dialog::Compress { checking: true, .. })
    }
}

fn title(ui: &mut Ui, t: &str, sub: &str) {
    widgets::dialog_title(ui, t, sub);
}

/// Keeps the cursor in a one-line field and says whether Enter was pressed.
/// Enter takes the focus away, so it must be looked at before asking for it.
fn focus_and_enter(ui: &Ui, r: &egui::Response) -> bool {
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if !r.has_focus() {
        r.request_focus();
    }
    enter
}

/// Multi-line text entry; right-to-left text gets a shaped preview.
fn text_area(ui: &mut Ui, text: &mut String, hint: &str, rows: usize) -> egui::Response {
    let p = pal(ui);
    let r = ui.add(egui::TextEdit::multiline(text).hint_text(hint).desired_width(f32::INFINITY).desired_rows(rows));
    if bidi::needs_native(text) {
        ui.label(RichText::new("Preview").size(11.5).color(p.faint));
        for line in text.lines() {
            bidi::label(ui, line, 14.0, false, p.text);
        }
    }
    r
}

fn pages_field(ui: &mut Ui, pages: &mut String, count: usize) -> Option<Vec<usize>> {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label("Pages");
        ui.add(egui::TextEdit::singleline(pages).desired_width(180.0).hint_text("all"));
    });
    match pdf::ranges::parse(if pages.trim().is_empty() { "all" } else { pages }, count) {
        Ok(v) => {
            ui.label(RichText::new(format!("{} of {count} pages. Examples: all, 1-3, 5, odd, even, last", v.len())).size(11.5).color(p.faint));
            Some(v)
        }
        Err(e) => {
            ui.label(RichText::new(e).size(11.5).color(p.danger));
            None
        }
    }
}

fn color_row(ui: &mut Ui, color: &mut [u8; 3]) {
    let mut c = Color32::from_rgb(color[0], color[1], color[2]);
    if ui.color_edit_button_srgba(&mut c).changed() {
        *color = [c.r(), c.g(), c.b()];
    }
}

impl App {
    /// Opens a tool by name (from Home, the Tools menu or the mode bar).
    pub fn open_dialog(&mut self, name: &str) {
        let needs_doc = !matches!(name, "merge" | "batch" | "compare" | "images" | "office");
        if needs_doc && self.docs.is_empty() {
            let key: &'static str = match name {
                "compress" => "compress",
                "security" => "security",
                "unlock" => "unlock",
                "privacy" => "privacy",
                "watermark" => "watermark",
                "headerfooter" => "headerfooter",
                "convert" => "convert",
                "ocr" => "ocr",
                "split" => "split",
                "digsign" => "digsign",
                "properties" => "properties",
                "organise" => "organise",
                "redact" => "redact",
                "sign" => "sign",
                "comment" => "comment",
                _ => "",
            };
            self.after_open = match key {
                "organise" => Some(super::app::AfterOpen::Tool(Tool::Organise)),
                "redact" => Some(super::app::AfterOpen::Tool(Tool::Redact)),
                "sign" => Some(super::app::AfterOpen::Tool(Tool::Signature)),
                "comment" => Some(super::app::AfterOpen::Tool(Tool::Highlight)),
                "" => None,
                k => Some(super::app::AfterOpen::Dialog(k)),
            };
            self.pick_and_open();
            return;
        }
        if needs_doc {
            self.tab = Tab::Viewer;
        }
        self.commit_field(self.active);
        let Some(d) = self.current() else {
            match name {
                "merge" => self.tab = Tab::Merge,
                "batch" => self.tab = Tab::Batch,
                "compare" => self.tab = Tab::Compare,
                "images" => {
                    self.tab = Tab::Merge;
                    self.merge_pick();
                }
                "office" => self.office_convert(),
                _ => {}
            }
            return;
        };
        let (id, n, page, sum) = (d.id, d.page_count(), d.page, d.sum.clone());
        match name {
            "saveas" => self.save(self.active, true),
            "close" => self.close_doc(self.active),
            "explorer" => {
                if let Some(p) = &sum.path {
                    let _ = crate::sys::show_in_explorer(p);
                } else {
                    self.toast("Save the document first.", false);
                }
            }
            "merge" => self.tab = Tab::Merge,
            "batch" => self.tab = Tab::Batch,
            "images" => {
                self.tab = Tab::Merge;
                self.merge_pick();
            }
            "office" => self.office_convert(),
            "compare" => {
                self.compare.a = sum.path.clone();
                self.tab = Tab::Compare;
            }
            "organise" => self.docs[self.active].set_tool(Tool::Organise),
            "redact" => self.docs[self.active].set_tool(Tool::Redact),
            "sign" => self.docs[self.active].set_tool(Tool::Signature),
            "comment" => self.docs[self.active].set_tool(Tool::Highlight),
            "exportfields" => {
                self.job(
                    move |s| {
                        let d = s.get_mut(id)?;
                        Ok::<_, String>(pdf::forms::export_tsv(&pdf::forms::fields(&mut d.doc)))
                    },
                    |app, r| match r {
                        Ok(t) if t.lines().count() > 1 => {
                            app.ctx.copy_text(t);
                            app.toast("Form values copied (paste them into a spreadsheet).", false);
                        }
                        Ok(_) => app.toast("This document has no form fields.", false),
                        Err(e) => app.toast(e, true),
                    },
                );
            }
            "compress" => self.dialog = Some(Dialog::Compress { preset: compress::Preset::Balanced, grayscale: false, remove_meta: false, checking: false, result: None }),
            "security" | "unlock" => {
                if sum.encrypted && name == "unlock" {
                    self.remove_password(id);
                } else {
                    self.dialog = Some(Dialog::Security { user: String::new(), owner: String::new(), allow: security::Allow::default(), show: false });
                }
            }
            "privacy" => {
                self.dialog = Some(Dialog::Privacy { report: None, scrub: lowlevel::Scrub::default() });
                self.job(move |s| s.plain_bytes(id).and_then(|b| lowlevel::privacy_report(&b)), |app, r| {
                    if let Some(Dialog::Privacy { report, .. }) = &mut app.dialog {
                        match r {
                            Ok(rep) => *report = Some(rep),
                            Err(e) => {
                                app.dialog = None;
                                app.toast(e, true);
                            }
                        }
                    }
                });
            }
            "watermark" => self.dialog = Some(Dialog::Watermark { wm: stamp::Watermark::default(), pages: "all".into(), image_mode: false }),
            "headerfooter" => {
                let marks = stamp::Marks { file_name: sum.name.clone(), ..Default::default() };
                self.dialog = Some(Dialog::HeaderFooter { marks, pages: "all".into() });
            }
            "convert" => self.dialog = Some(Dialog::Convert { kind: 0, dpi: self.settings.image_dpi, quality: self.settings.jpeg_quality, pages: "all".into() }),
            "ocr" => {
                if self.ocr_languages.is_none() {
                    self.spawn(pdf::ocr::languages, |app, l| app.ocr_languages = Some(l));
                }
                self.dialog = Some(Dialog::Ocr { lang: self.settings.ocr_language.clone(), pages: "all".into(), skip_text: true });
            }
            "split" => self.dialog = Some(Dialog::Split { mode: 0, n: 1, ranges: format!("1-{}", (n / 2).max(1)), size_mb: 5.0 }),
            "digsign" => {
                let certs = digsig::store_certificates();
                self.dialog = Some(Dialog::DigSign(Box::new(DigSignDraft {
                    use_file: certs.is_empty(),
                    certs,
                    file: None,
                    password: String::new(),
                    chosen: 0,
                    reason: String::new(),
                    location: String::new(),
                    visible: true,
                    error: String::new(),
                })));
            }
            "properties" => self.dialog = Some(Dialog::Properties { title: sum.title.clone(), author: sum.author.clone(), subject: sum.subject.clone(), keywords: sum.keywords.clone() }),
            "nup" => self.dialog = Some(Dialog::NUp { per_sheet: 2 }),
            "flatten" => self.dialog = Some(Dialog::Flatten),
            _ => {
                let _ = page;
            }
        }
    }

    pub fn remove_password(&mut self, id: DocId) {
        self.transform(id, "Removing the password…", |bytes| Ok((bytes, "Password removed. Save to keep the change.".into())));
    }

    /// Microsoft Office or LibreOffice files to PDF.
    pub fn office_convert(&mut self) {
        let Some(conv) = pdf::convert::find_office() else {
            self.toast("Word, Excel and PowerPoint files can be converted when Microsoft Office or LibreOffice is installed. Neither was found. Tip: print from any program to \"Microsoft Print to PDF\".", true);
            return;
        };
        let Some(files) = rfd::FileDialog::new().add_filter("Documents", &pdf::convert::OFFICE_EXTS).pick_files() else { return };
        let total = files.len();
        let stop = self.start_busy(format!("Converting with {}…", conv.name()), total, true);
        let progress = self.progress_sender();
        let name = conv.name();
        self.spawn(
            move || {
                let mut out = Vec::new();
                for (k, f) in files.iter().enumerate() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    progress(format!("Converting with {name}…"), k, total);
                    let tmp = std::env::temp_dir().join(format!("pkf-office-{}-{k}.pdf", std::process::id()));
                    let r = pdf::convert::office_to_pdf(&conv, f, &tmp, &stop).and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string()));
                    let _ = std::fs::remove_file(&tmp);
                    out.push((f.clone(), r));
                }
                out
            },
            |app, results| {
                app.busy = None;
                for (f, r) in results {
                    match r {
                        Ok(bytes) => app.open_bytes(bytes, f.with_extension("pdf").file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                        Err(e) => app.toast(format!("{}: {e}", f.display()), true),
                    }
                }
            },
        );
    }

    /// Shows the open dialog, if any.
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.dialog.take() else { return };
        let p = pal_ctx(ctx);
        let mut keep = true;
        let mut dismissed = false;
        let modal = egui::Modal::new(egui::Id::new("dialog")).frame(widgets::modal_frame(&p)).show(ctx, |ui| {
            keep = self.dialog_body(ui, &mut dlg);
        });
        // Not while the question is being answered in this very frame.
        if keep && modal.should_close() && dlg.closable() {
            keep = false;
            dismissed = true;
        }
        if dismissed {
            self.dialog = Some(dlg);
            self.dismiss_dialog();
            return;
        }
        if keep && self.dialog.is_none() {
            self.dialog = Some(dlg);
        }
    }

    /// Draws one dialog; returns false when it should close.
    fn dialog_body(&mut self, ui: &mut Ui, dlg: &mut Dialog) -> bool {
        let p = pal(ui);
        let i = self.active;
        let cur = self.docs.get(i).map(|d| (d.id, d.page_count(), d.page));
        let (id, count, page_now) = cur.unwrap_or((0, 0, 0));
        match dlg {
            Dialog::Password { path, pw, wrong } => {
                ui.set_width(400.0);
                title(ui, "Password needed", &path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
                widgets::para(ui, "This PDF is protected. Type its password to open it.");
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(pw).password(true).desired_width(f32::INFINITY).hint_text("Password"));
                let mut go = focus_and_enter(ui, &r);
                if *wrong {
                    ui.label(RichText::new("That password did not open the file.").color(p.danger).size(12.5));
                }
                ui.add_space(10.0);
                let mut close = false;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Open", !pw.is_empty()).clicked() {
                        go = true;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        close = true;
                    }
                });
                if go && !pw.is_empty() {
                    let (path, pw) = (path.clone(), pw.clone());
                    self.open_path(path, pw);
                    return false;
                }
                if close {
                    self.after_open = None;
                }
                !close
            }
            Dialog::ConfirmClose { id, name, quit } => {
                ui.set_width(420.0);
                title(ui, "Save changes?", name);
                widgets::para(ui, "This document has changes that are not saved.");
                ui.add_space(10.0);
                let (id, quit) = (*id, *quit);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Save", true).clicked() {
                        if let Some(idx) = self.docs.iter().position(|d| d.id == id) {
                            let target = match &self.docs[idx].sum.path {
                                Some(p) => Some(p.clone()),
                                None => {
                                    let name = self.docs[idx].sum.name.clone();
                                    self.ask_save_path(&name, "pdf", Some(id))
                                }
                            };
                            if let Some(path) = target {
                                self.save_to(id, path, true);
                                out = false;
                            }
                        }
                    }
                    if widgets::ghost_button(ui, "Don't save").clicked() {
                        self.dialog = None;
                        self.close_doc_now(id);
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        if quit {
                            self.quitting = false;
                        }
                        out = false;
                    }
                });
                out
            }
            Dialog::Note { .. } | Dialog::TextBox { .. } | Dialog::AddText { .. } => {
                let kind = match dlg {
                    Dialog::Note { .. } => 0,
                    Dialog::TextBox { .. } => 1,
                    _ => 2,
                };
                let (page, at) = match dlg {
                    Dialog::Note { page, at, .. } | Dialog::TextBox { page, at, .. } | Dialog::AddText { page, at, .. } => (*page, *at),
                    _ => unreachable!(),
                };
                let text = match dlg {
                    Dialog::Note { text, .. } | Dialog::TextBox { text, .. } | Dialog::AddText { text, .. } => text,
                    _ => unreachable!(),
                };
                let _ = (page, at);
                ui.set_width(440.0);
                let (t, sub) = match kind {
                    0 => ("Add a note", "A note icon on the page; the text shows when it is opened."),
                    1 => ("Add a comment box", "A text comment drawn on the page. It can be moved or deleted later."),
                    _ => ("Add text", "The text becomes part of the page, in the colour and size chosen in the bar above."),
                };
                title(ui, t, sub);
                let r = text_area(ui, text, "Type here (any language)", 4);
                r.request_focus();
                ui.add_space(10.0);
                let mut done = false;
                let mut close = false;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Add", !text.trim().is_empty()).clicked() {
                        done = true;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        close = true;
                    }
                });
                if done {
                    let text = text.clone();
                    let author = self.settings.author.clone();
                    let c = self.tool_color;
                    let color = [c[0], c[1], c[2], 255];
                    match kind {
                        0 => self.edit(id, Some(vec![page]), "Note added.", move |doc| {
                            let mut p = doc.page(page)?;
                            pdf::annot::add_note(&mut p, at.0, at.1, &text, [255, 200, 40, 255], &author)
                        }),
                        1 => self.edit(id, Some(vec![page]), "", move |doc| {
                            let mut p = doc.page(page)?;
                            pdf::annot::add_text_box(&mut p, at.0, at.1, &text, 12.0, color, Some(pdf::annot::BOX_PAPER), &author).map(|_| ())
                        }),
                        _ => {
                            let st = pdf::TextStyle { size: self.text_size, color, style: self.text_style, align: pdf::textdraw::Align::Auto, angle: 0.0 };
                            self.edit(id, Some(vec![page]), "Text added.", move |doc| stamp::place_text(doc, page, &text, at.0, at.1, &st).map(|_| ()));
                        }
                    }
                    return false;
                }
                !close
            }
            Dialog::EditAnnot { page, index, text } => {
                ui.set_width(440.0);
                title(ui, "Comment", "Change the text, or delete the comment.");
                text_area(ui, text, "Text", 4);
                ui.add_space(10.0);
                let (page, index) = (*page, *index);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Save", true).clicked() {
                        let t = text.clone();
                        self.edit(id, Some(vec![page]), "", move |doc| {
                            let mut p = doc.page(page)?;
                            pdf::annot::set_contents(&mut p, index, &t)
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, &Icon::DELETE.with("Delete")).clicked() {
                        self.edit(id, Some(vec![page]), "Comment deleted.", move |doc| {
                            let mut p = doc.page(page)?;
                            pdf::annot::delete(&mut p, index)
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Crop { page, area, all } => {
                ui.set_width(420.0);
                title(ui, "Crop pages", "Only the area you dragged stays visible. The rest is hidden, not deleted, and can be restored with Undo.");
                ui.horizontal(|ui| {
                    if widgets::radio(ui, !*all, &format!("This page ({})", *page + 1)) {
                        *all = false;
                    }
                    if widgets::radio(ui, *all, "All pages") {
                        *all = true;
                    }
                });
                ui.add_space(10.0);
                let mut out = true;
                let (page, area, all) = (*page, *area, *all);
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Crop", true).clicked() {
                        let pages: Vec<usize> = if all { (0..count).collect() } else { vec![page] };
                        let pv = pages.clone();
                        self.edit(id, Some(pv), "Cropped.", move |doc| stamp::crop_to(doc, &pages, area));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Trim white margins").on_hover_text("Crop each page to its content").clicked() {
                        let pages: Vec<usize> = if all { (0..count).collect() } else { vec![page] };
                        let pv = pages.clone();
                        self.edit(id, Some(pv), "White margins trimmed.", move |doc| {
                            for p in pages {
                                let r = stamp::content_area(doc, p)?;
                                stamp::crop_to(doc, &[p], r)?;
                            }
                            Ok(())
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Choice { page, annot, name, options, selected } => {
                ui.set_width(360.0);
                title(ui, "Choose", name);
                let mut pick = None;
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (k, o) in options.iter().enumerate() {
                        if widgets::radio(ui, *selected == Some(k), o) {
                            pick = Some(k);
                        }
                    }
                });
                if let Some(k) = pick {
                    let (page, annot) = (*page, *annot);
                    self.edit(id, Some(vec![page]), "", move |doc| pdf::forms::choose(doc, page, annot, k));
                    return false;
                }
                ui.add_space(8.0);
                !widgets::ghost_button(ui, "Cancel").clicked()
            }
            Dialog::OpenLink(url) => {
                ui.set_width(440.0);
                title(ui, "Open this link?", "");
                ui.add(egui::Label::new(RichText::new(url.as_str()).color(p.accent)).wrap());
                widgets::para(ui, "It opens in your web browser or mail program.");
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Open", true).clicked() {
                        if !self.demo {
                            let _ = crate::sys::open(url.as_str());
                        }
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Copy link").clicked() {
                        ui.ctx().copy_text(url.clone());
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Signature(s) => self.signature_dialog(ui, s),
            Dialog::DigSign(s) => self.digsign_dialog(ui, s),
            Dialog::RedactSearch { text, whole_word } => {
                ui.set_width(420.0);
                title(ui, "Mark text for redaction", "Every place the text appears is marked. You can check the marks before applying.");
                let r = widgets::text_field(ui, text, "Text to remove, for example a name or number", 372.0);
                let mut go = focus_and_enter(ui, &r);
                widgets::checkbox(ui, whole_word, "Whole words only");
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Mark all", !text.trim().is_empty()).clicked() {
                        go = true;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                if go && !text.trim().is_empty() {
                    let q = text.trim().to_string();
                    let term = q.clone();
                    let opts = pdf::search::Options { whole_word: *whole_word, ..Default::default() };
                    self.job(
                        move |s| {
                            let n = s.get(id).map(|d| d.doc.page_count()).unwrap_or(0);
                            let mut marks = Vec::new();
                            for pg in 0..n {
                                if let Ok(data) = s.page_data(id, pg) {
                                    let prep = pdf::search::prepare(&data.chars, &opts);
                                    for (a, b) in pdf::search::find(&prep, &q, &opts) {
                                        for r in pdf::search::rects(&data.chars, a, b) {
                                            marks.push((pg, r));
                                        }
                                    }
                                }
                            }
                            marks
                        },
                        move |app, marks| {
                            let n = marks.len();
                            if let Some(d) = app.docs.iter_mut().find(|d| d.id == id) {
                                d.marks.extend(marks);
                                d.redact_terms.push((term, opts));
                            }
                            app.toast(if n == 0 { "The text was not found.".to_string() } else { format!("{n} areas marked. Check them, then press Apply redaction.") }, n == 0);
                        },
                    );
                    out = false;
                }
                out
            }
            Dialog::RedactApply { fill_black } => {
                ui.set_width(460.0);
                let n = self.docs.get(i).map(|d| d.marks.len()).unwrap_or(0);
                title(ui, "Apply redaction", &format!("{n} marked areas"));
                widgets::note_card(ui, Icon::WARNING, p.warn, "Text, pictures and drawings under the marks are removed from the file for good. Comments, links and form fields that touch the marks are deleted, text marked by searching is also removed from the properties, bookmarks and comments, and any password is removed. Undo works until you close the document.");
                ui.add_space(6.0);
                widgets::checkbox(ui, fill_black, "Draw black boxes where content was removed");
                ui.add_space(10.0);
                let mut out = true;
                let fill = if *fill_black { Some([0u8, 0, 0]) } else { None };
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Remove for good", n > 0).clicked() {
                        let marks = self.docs[i].marks.clone();
                        let terms = self.docs[i].redact_terms.clone();
                        self.transform(id, "Removing the marked content…", move |bytes| {
                            let (out, rep) = pdf::redact::redact_with_terms(bytes, "", &marks, fill, &terms)?;
                            if rep.leaks > 0 {
                                return Err(format!("{} characters could not be removed safely, so nothing was changed.", rep.leaks));
                            }
                            let mut msg = format!("Removed {} characters", rep.chars_removed);
                            if rep.images_changed > 0 {
                                msg.push_str(&format!(", {} picture areas", rep.images_changed));
                            }
                            if rep.objects_removed > 0 {
                                msg.push_str(&format!(", {} drawings", rep.objects_removed));
                            }
                            if rep.paths_cut > 0 {
                                msg.push_str(&format!(", {} drawings cut", rep.paths_cut));
                            }
                            if rep.annots_removed > 0 {
                                msg.push_str(&format!(", {} comments, links or fields", rep.annots_removed));
                            }
                            if rep.metadata_scrubbed > 0 {
                                msg.push_str(&format!(", {} places in properties, bookmarks or comments", rep.metadata_scrubbed));
                            }
                            msg.push_str(". Checked: no text is left under the boxes.");
                            Ok((out, msg))
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Watermark { wm, pages, image_mode } => {
                ui.set_width(480.0);
                title(ui, "Watermark", "Text or a picture across the pages.");
                ui.horizontal(|ui| {
                    if widgets::radio(ui, !*image_mode, "Text") {
                        *image_mode = false;
                    }
                    if widgets::radio(ui, *image_mode, "Picture") {
                        *image_mode = true;
                    }
                });
                if *image_mode {
                    ui.horizontal(|ui| {
                        if widgets::ghost_button(ui, &Icon::IMAGE.with("Choose picture…")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "bmp", "gif", "webp"]).pick_file() {
                                wm.image = Some(f);
                            }
                        }
                        if let Some(f) = &wm.image {
                            ui.label(RichText::new(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).color(p.muted));
                        }
                    });
                    ui.add(egui::Slider::new(&mut wm.image_scale, 0.1..=1.0).text("width of page"));
                } else {
                    wm.image = None;
                    widgets::text_field(ui, &mut wm.text, "CONFIDENTIAL", 432.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut wm.size, 12.0..=160.0).text("size"));
                        color_row(ui, &mut wm.color);
                    });
                }
                ui.add(egui::Slider::new(&mut wm.opacity, 0.05..=1.0).text("opacity"));
                ui.add(egui::Slider::new(&mut wm.angle, -90.0..=90.0).text("angle"));
                ui.horizontal(|ui| {
                    ui.label("Position");
                    egui::ComboBox::from_id_salt("wmspot").selected_text(format!("{:?}", wm.spot)).show_ui(ui, |ui| {
                        for s in [stamp::Spot::Center, stamp::Spot::TopLeft, stamp::Spot::TopCenter, stamp::Spot::TopRight, stamp::Spot::BottomLeft, stamp::Spot::BottomCenter, stamp::Spot::BottomRight] {
                            ui.selectable_value(&mut wm.spot, s, format!("{s:?}"));
                        }
                    });
                    widgets::checkbox(ui, &mut wm.behind, "Behind the content");
                });
                let sel = pages_field(ui, pages, count);
                ui.add_space(10.0);
                let mut out = true;
                let ok = sel.is_some() && (if *image_mode { wm.image.is_some() } else { !wm.text.trim().is_empty() });
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Add watermark", ok).clicked() {
                        let pages = sel.clone().unwrap_or_default();
                        let w = wm.clone();
                        let pv = pages.clone();
                        self.edit(id, Some(pv), "Watermark added.", move |doc| stamp::watermark(doc, &pages, &w));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::HeaderFooter { marks, pages } => {
                ui.set_width(560.0);
                title(ui, "Header, footer and page numbers", "Placeholders: {page} {pages} {date} {file} {bates}");
                ui.horizontal(|ui| {
                    if widgets::ghost_button(ui, "Page numbers").clicked() {
                        marks.texts = Default::default();
                        marks.texts[4] = "{page}".into();
                    }
                    if widgets::ghost_button(ui, "Page X of Y").clicked() {
                        marks.texts = Default::default();
                        marks.texts[4] = "Page {page} of {pages}".into();
                    }
                    if widgets::ghost_button(ui, "Bates numbers").clicked() {
                        marks.texts = Default::default();
                        marks.texts[5] = "{bates}".into();
                    }
                    if widgets::ghost_button(ui, "Clear").clicked() {
                        marks.texts = Default::default();
                    }
                });
                ui.add_space(4.0);
                let labels = ["Top left", "Top centre", "Top right", "Bottom left", "Bottom centre", "Bottom right"];
                egui::Grid::new("hf").num_columns(3).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                    for row in 0..2 {
                        for col in 0..3 {
                            let k = row * 3 + col;
                            ui.vertical(|ui| {
                                ui.label(RichText::new(labels[k]).size(11.5).color(p.faint));
                                widgets::text_field(ui, &mut marks.texts[k], "", 170.0);
                            });
                        }
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut marks.size, 6.0..=24.0).text("size"));
                    color_row(ui, &mut marks.color);
                    ui.add(egui::DragValue::new(&mut marks.margin).range(6.0..=100.0).prefix("margin "));
                    ui.add(egui::DragValue::new(&mut marks.first_number).range(0..=99999).prefix("first number "));
                });
                if marks.texts.iter().any(|t| t.contains("{bates}")) {
                    ui.horizontal(|ui| {
                        ui.label("Bates");
                        ui.add(egui::TextEdit::singleline(&mut marks.bates_prefix).desired_width(70.0).hint_text("prefix"));
                        ui.add(egui::DragValue::new(&mut marks.bates_start).prefix("start "));
                        ui.add(egui::DragValue::new(&mut marks.bates_digits).range(1..=12).prefix("digits "));
                        ui.add(egui::TextEdit::singleline(&mut marks.bates_suffix).desired_width(60.0).hint_text("suffix"));
                    });
                }
                let date = stamp::today();
                let sample = marks.texts.iter().filter(|t| !t.trim().is_empty()).map(|t| stamp::expand(t, marks, 0, count, &date)).collect::<Vec<_>>().join("   ·   ");
                if !sample.is_empty() {
                    ui.label(RichText::new(format!("First page: {sample}")).size(12.0).color(p.muted));
                }
                let sel = pages_field(ui, pages, count);
                ui.add_space(10.0);
                let mut out = true;
                let ok = sel.is_some() && marks.texts.iter().any(|t| !t.trim().is_empty());
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Add", ok).clicked() {
                        let pages = sel.clone().unwrap_or_default();
                        let m = marks.clone();
                        let pv = pages.clone();
                        self.edit(id, Some(pv), "Added to the pages.", move |doc| stamp::header_footer(doc, &pages, &m));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Compress { preset, grayscale, remove_meta, checking, result } => {
                ui.set_width(480.0);
                title(ui, "Compress", "Pictures are scaled to the size they are shown at and stored again; unused data is removed.");
                let presets = [
                    (compress::Preset::Light, "Light", "200 dpi pictures, high quality. For printing."),
                    (compress::Preset::Balanced, "Balanced", "144 dpi, good quality. For e-mail and sharing."),
                    (compress::Preset::Strong, "Smallest", "96 dpi, lower quality. For uploads with size limits."),
                ];
                let mut changed = false;
                for (pr, t, sub) in presets {
                    if widgets::radio_card(ui, *preset == pr, t, sub) {
                        *preset = pr;
                        changed = true;
                    }
                }
                changed |= widgets::checkbox(ui, grayscale, "Make pictures black and white").changed();
                changed |= widgets::checkbox(ui, remove_meta, "Remove document information (author, title…)").changed();
                if changed {
                    *result = None;
                }
                ui.add_space(6.0);
                let opts = compress::Options { grayscale: *grayscale, remove_metadata: *remove_meta, ..preset.options() };
                match (result.as_ref(), *checking) {
                    (_, true) => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(RichText::new("Working out the new size…").color(p.muted));
                        });
                    }
                    (Some((before, after, imgs)), false) => {
                        let pct = if *before > 0 { 100.0 - *after as f32 * 100.0 / *before as f32 } else { 0.0 };
                        let text = if after >= before {
                            format!("{} — this file is already as small as these settings make it.", pdf::human_size(*before))
                        } else {
                            format!("{}  →  {}   ({pct:.0}% smaller, {imgs} pictures changed)", pdf::human_size(*before), pdf::human_size(*after))
                        };
                        widgets::note_card(ui, Icon::COMPRESS, if after < before { p.ok } else { p.info }, &text);
                    }
                    (None, false) => {
                        if widgets::ghost_button(ui, "Show the new size").clicked() {
                            *checking = true;
                            self.job(
                                move |s| s.plain_bytes(id).and_then(|b| compress::compress(&b, &opts)),
                                |app, r| {
                                    if let Some(Dialog::Compress { checking, result, .. }) = &mut app.dialog {
                                        *checking = false;
                                        match r {
                                            Ok(o) => *result = Some((o.before, o.after, o.images_changed)),
                                            Err(e) => app.toast(e, true),
                                        }
                                    }
                                },
                            );
                        }
                    }
                }
                ui.add_space(10.0);
                let mut out = true;
                let busy = *checking;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Compress", !busy).clicked() {
                        self.transform(id, "Compressing…", move |bytes| {
                            let o = compress::compress(&bytes, &opts)?;
                            let msg = if o.after < o.before {
                                format!("{} → {}. Save to keep the smaller file.", pdf::human_size(o.before), pdf::human_size(o.after))
                            } else {
                                "The file is already as small as these settings make it.".to_string()
                            };
                            Ok((o.bytes, msg))
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() && !busy {
                        out = false;
                    }
                });
                out
            }
            Dialog::Security { user, owner, allow, show } => {
                ui.set_width(500.0);
                let encrypted = self.docs.get(i).map(|d| d.sum.encrypted).unwrap_or(false);
                title(ui, "Password and permissions", "AES-256 encryption, readable in every current PDF reader.");
                if encrypted {
                    widgets::note_card(ui, Icon::LOCK, p.info, "This document is protected now. You can remove the protection or set a new password.");
                    ui.add_space(4.0);
                    if widgets::ghost_button(ui, &Icon::UNLOCK.with("Remove password and permissions")).clicked() {
                        self.remove_password(id);
                        return false;
                    }
                    ui.add_space(6.0);
                }
                ui.label(RichText::new("Password to open").font(semibold(13.0)));
                ui.add(egui::TextEdit::singleline(user).password(!*show).desired_width(f32::INFINITY).hint_text("Leave empty to let anyone open it"));
                ui.label(RichText::new("Password to change permissions").font(semibold(13.0)));
                ui.add(egui::TextEdit::singleline(owner).password(!*show).desired_width(f32::INFINITY).hint_text("Optional; a random one is used when empty"));
                widgets::checkbox(ui, show, "Show passwords");
                ui.add_space(4.0);
                ui.label(RichText::new("Readers may").font(semibold(13.0)));
                ui.horizontal_wrapped(|ui| {
                    widgets::checkbox(ui, &mut allow.print, "Print");
                    widgets::checkbox(ui, &mut allow.print_high_quality, "Print in high quality");
                    widgets::checkbox(ui, &mut allow.copy, "Copy text and pictures");
                    widgets::checkbox(ui, &mut allow.edit, "Change the document");
                    widgets::checkbox(ui, &mut allow.annotate, "Add comments");
                    widgets::checkbox(ui, &mut allow.fill_forms, "Fill in forms");
                    widgets::checkbox(ui, &mut allow.assemble, "Insert, delete and rotate pages");
                });
                ui.label(RichText::new("Permissions are a request that most programs honour; only the password to open truly locks the content.").size(11.5).color(p.faint));
                ui.add_space(10.0);
                let ok = !user.is_empty() || !owner.is_empty() || !allow.everything();
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Protect", ok).clicked() {
                        let (u, o, a) = (user.clone(), owner.clone(), *allow);
                        let msg = if u.is_empty() { "Permissions set. Save to keep them." } else { "Password set. Save to keep it." };
                        self.transform_pw(id, "Encrypting…", u.clone(), move |bytes| Ok((security::protect(&bytes, &u, &o, a)?, msg.to_string())));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Privacy { report, scrub } => {
                ui.set_width(500.0);
                title(ui, "Remove hidden information", "Data a reader does not see but that travels with the file.");
                match report {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label("Looking…");
                        });
                    }
                    Some(r) => {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            if r.info.is_empty() && !r.has_xmp {
                                ui.label(RichText::new("No document information.").color(p.muted));
                            }
                            for (k, v) in &r.info {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(k).font(semibold(12.5)));
                                    bidi::label(ui, v, 12.5, false, p.muted);
                                });
                            }
                            if r.has_xmp {
                                ui.label(RichText::new("XMP metadata (the same information in XML)").size(12.5));
                            }
                        });
                        let line = |ui: &mut Ui, n: usize, what: &str| {
                            if n > 0 {
                                ui.label(RichText::new(format!("• {n} {what}")).size(12.5));
                            }
                        };
                        line(ui, r.annotations_with_authors, "comments with author names");
                        line(ui, r.embedded_files, "attached files");
                        line(ui, r.thumbnails, "stored page thumbnails");
                        if r.javascript {
                            ui.label(RichText::new("• JavaScript").size(12.5));
                        }
                        ui.add_space(4.0);
                        widgets::checkbox(ui, &mut scrub.info_and_xmp, "Document information and XMP");
                        widgets::checkbox(ui, &mut scrub.annotation_authors, "Author names on comments");
                        widgets::checkbox(ui, &mut scrub.javascript, "JavaScript and automatic actions");
                        widgets::checkbox(ui, &mut scrub.embedded_files, "Attached files");
                        widgets::checkbox(ui, &mut scrub.thumbnails, "Stored thumbnails");
                    }
                }
                ui.add_space(10.0);
                let mut out = true;
                let ready = report.is_some();
                let what = *scrub;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Remove", ready).clicked() {
                        self.transform(id, "Removing hidden information…", move |bytes| Ok((lowlevel::scrub(&bytes, what)?, "Hidden information removed. Save to keep the change.".into())));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Convert { kind, dpi, quality, pages } => {
                ui.set_width(460.0);
                title(ui, "Convert", "Pages to pictures, or the text of the pages.");
                let kinds = ["PNG pictures", "JPEG pictures", "Text file"];
                if let Some(k) = widgets::segmented(ui, &kinds, *kind) {
                    *kind = k;
                }
                ui.add_space(4.0);
                if *kind < 2 {
                    ui.horizontal(|ui| {
                        ui.label("Resolution");
                        for v in [72u32, 150, 300, 600] {
                            if widgets::radio(ui, *dpi == v, &format!("{v} dpi")) {
                                *dpi = v;
                            }
                        }
                    });
                    if *kind == 1 {
                        ui.add(egui::Slider::new(quality, 40..=100).text("quality"));
                    }
                }
                let sel = pages_field(ui, pages, count);
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Convert", sel.is_some()).clicked() {
                        let pages = sel.clone().unwrap_or_default();
                        self.settings.image_dpi = *dpi;
                        self.settings.jpeg_quality = *quality;
                        self.run_convert(id, *kind, *dpi, *quality, pages);
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Ocr { lang, pages, skip_text } => {
                ui.set_width(500.0);
                title(ui, "Recognise text (OCR)", "Makes scanned pages searchable: the recognised words are laid invisibly over the scan.");
                match &self.ocr_languages {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label("Asking Windows which languages it can read…");
                        });
                    }
                    Some(langs) if langs.is_empty() => {
                        widgets::note_card(ui, Icon::WARNING, p.warn, "Windows has no text recognition installed. Add a language with its \"Optical character recognition\" part in Settings > Time & language > Language & region.");
                    }
                    Some(langs) => {
                        if lang.is_empty() || !langs.iter().any(|(t, _)| t == lang) {
                            *lang = langs[0].0.clone();
                        }
                        ui.horizontal(|ui| {
                            ui.label("Language");
                            let shown = langs.iter().find(|(t, _)| t == lang).map(|(_, n)| n.clone()).unwrap_or_default();
                            egui::ComboBox::from_id_salt("ocrlang").selected_text(shown).show_ui(ui, |ui| {
                                for (t, n) in langs {
                                    ui.selectable_value(lang, t.clone(), n);
                                }
                            });
                        });
                    }
                }
                ui.label(RichText::new("Windows reads the languages whose OCR pack is installed. Arabic has one; Kurdish (Sorani) has none yet, so Kurdish scans cannot be recognised.").size(11.5).color(p.faint));
                widgets::checkbox(ui, skip_text, "Skip pages that already have text");
                let sel = pages_field(ui, pages, count);
                ui.add_space(10.0);
                let ready = self.ocr_languages.as_ref().map(|l| !l.is_empty()).unwrap_or(false) && sel.is_some();
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Recognise", ready).clicked() {
                        self.settings.ocr_language = lang.clone();
                        self.run_ocr(id, lang.clone(), sel.clone().unwrap_or_default(), *skip_text);
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Split { mode, n, ranges, size_mb } => {
                ui.set_width(480.0);
                title(ui, "Split", "Makes several PDFs from this one. The document itself is not changed.");
                let modes = ["Every N pages", "By ranges", "At bookmarks", "By file size", "Every page"];
                for (k, m) in modes.iter().enumerate() {
                    if widgets::radio(ui, *mode == k, m) {
                        *mode = k;
                    }
                }
                match *mode {
                    0 => {
                        ui.add(egui::DragValue::new(n).range(1..=count.max(1)).prefix("pages per file: "));
                    }
                    1 => {
                        ui.add(egui::TextEdit::singleline(ranges).desired_width(f32::INFINITY).hint_text("1-3; 4-6; 7"));
                        ui.label(RichText::new("One file per range; separate ranges with ;").size(11.5).color(p.faint));
                    }
                    3 => {
                        ui.add(egui::Slider::new(size_mb, 0.5..=50.0).text("MB at most"));
                    }
                    _ => {}
                }
                let split_mode = match *mode {
                    0 => Some(pdf::organize::SplitMode::EveryN(*n)),
                    1 => {
                        let parts: Result<Vec<Vec<usize>>, String> = ranges.split(';').filter(|s| !s.trim().is_empty()).map(|s| pdf::ranges::parse(s, count)).collect();
                        match parts {
                            Ok(v) if !v.is_empty() => Some(pdf::organize::SplitMode::Ranges(v)),
                            Ok(_) => None,
                            Err(e) => {
                                ui.label(RichText::new(e).color(p.danger).size(12.0));
                                None
                            }
                        }
                    }
                    2 => Some(pdf::organize::SplitMode::Bookmarks),
                    3 => Some(pdf::organize::SplitMode::MaxSize((*size_mb * 1024.0 * 1024.0) as u64)),
                    _ => Some(pdf::organize::SplitMode::Single),
                };
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Choose folder and split", split_mode.is_some()).clicked() {
                        if let Some(m) = split_mode.clone() {
                            self.run_split(id, m);
                        }
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Properties { title: t, author, subject, keywords } => {
                ui.set_width(520.0);
                let sum = self.docs.get(i).map(|d| d.sum.clone()).unwrap_or_default();
                title(ui, "Document properties", &sum.name);
                egui::Grid::new("props").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Title");
                    widgets::text_field(ui, t, "", 380.0);
                    ui.end_row();
                    ui.label("Author");
                    widgets::text_field(ui, author, "", 380.0);
                    ui.end_row();
                    ui.label("Subject");
                    widgets::text_field(ui, subject, "", 380.0);
                    ui.end_row();
                    ui.label("Keywords");
                    widgets::text_field(ui, keywords, "", 380.0);
                    ui.end_row();
                });
                ui.add_space(6.0);
                let info = [
                    ("Pages", sum.pages.len().to_string()),
                    ("PDF version", sum.version.map(|v| format!("{}.{}", v / 10, v % 10)).unwrap_or_default()),
                    ("Made with", sum.creator.clone()),
                    ("PDF producer", sum.producer.clone()),
                    ("Created", super::viewer::pretty_pdf_date(&sum.created)),
                    ("Changed", super::viewer::pretty_pdf_date(&sum.modified)),
                    ("Protection", if sum.encrypted { "Password or permissions".into() } else { "None".into() }),
                    ("Form", if sum.has_forms { "Yes".into() } else { "No".into() }),
                    ("Signatures", sum.signatures.to_string()),
                ];
                egui::Grid::new("propinfo").num_columns(2).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
                    for (k, v) in info {
                        if v.is_empty() {
                            continue;
                        }
                        ui.label(RichText::new(k).size(12.5).color(p.muted));
                        bidi::label(ui, &v, 12.5, false, p.text);
                        ui.end_row();
                    }
                });
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Save properties", true).clicked() {
                        let mut values = std::collections::BTreeMap::new();
                        values.insert("Title".to_string(), t.clone());
                        values.insert("Author".to_string(), author.clone());
                        values.insert("Subject".to_string(), subject.clone());
                        values.insert("Keywords".to_string(), keywords.clone());
                        self.transform(id, "Saving properties…", move |bytes| Ok((lowlevel::write_info(&bytes, &values)?, "Properties changed. Save to keep them.".into())));
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Close").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::NUp { per_sheet } => {
                ui.set_width(420.0);
                title(ui, "Pages per sheet", "A new document with several pages on each A4 sheet (for handouts).");
                ui.horizontal(|ui| {
                    for v in [2usize, 4, 6, 9] {
                        if widgets::radio(ui, *per_sheet == v, &v.to_string()) {
                            *per_sheet = v;
                        }
                    }
                });
                ui.add_space(10.0);
                let mut out = true;
                let k = *per_sheet;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Make", true).clicked() {
                        let name = self.docs.get(i).map(|d| d.sum.name.clone()).unwrap_or_default();
                        let stem = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        self.job(move |s| pdf::organize::n_up(&s.get(id)?.doc, k, pdf::A4), move |app, r| match r {
                            Ok(b) => app.open_bytes(b, format!("{stem} ({k} per sheet).pdf")),
                            Err(e) => app.toast(e, true),
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                out
            }
            Dialog::Flatten => {
                ui.set_width(440.0);
                title(ui, "Flatten form and comments", "Field values and comments become ordinary page content: they look the same but can no longer be changed.");
                ui.add_space(10.0);
                let mut out = true;
                widgets::button_row(ui, |ui| {
                    if widgets::primary_button(ui, "Flatten", true).clicked() {
                        self.edit(id, None, "Flattened.", move |doc| {
                            let n = doc.page_count();
                            pdf::forms::flatten(doc, &(0..n).collect::<Vec<_>>()).map(|_| ())
                        });
                        out = false;
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        out = false;
                    }
                });
                let _ = page_now;
                out
            }
        }
    }

    fn run_convert(&mut self, id: DocId, kind: usize, dpi: u32, quality: u8, pages: Vec<usize>) {
        let name = self.docs.iter().find(|d| d.id == id).map(|d| d.sum.name.clone()).unwrap_or_default();
        let stem = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "page".into());
        if self.demo {
            self.demo_toast();
            return;
        }
        if kind == 2 {
            let Some(path) = self.ask_save_path(&name, "txt", None) else { return };
            self.job(
                move |s| {
                    let t = pdf::convert::to_text(&s.get(id)?.doc, &pages)?;
                    let mut bytes = vec![0xEF, 0xBB, 0xBF];
                    bytes.extend_from_slice(t.as_bytes());
                    crate::sys::write_atomic(&path, &bytes).map_err(|e| e.to_string()).map(|_| path)
                },
                |app, r| match r {
                    Ok(p) => app.toast(format!("Text saved to {}", p.display()), false),
                    Err(e) => app.toast(e, true),
                },
            );
            return;
        }
        let Some(dir) = self.ask_folder() else { return };
        let total = pages.len();
        let stop = self.start_busy("Saving pictures…", total, true);
        let progress = self.progress_sender();
        let fmt = if kind == 0 { pdf::convert::ImageFormat::Png } else { pdf::convert::ImageFormat::Jpeg };
        self.job(
            move |s| {
                let doc = &s.get(id)?.doc;
                pdf::convert::to_images(doc, &pages, dpi as f32, fmt, quality, &dir, &stem, |d, t| {
                    progress("Saving pictures…".into(), d, t);
                    !stop.load(Ordering::Relaxed)
                }).map(|f| (f.len(), dir))
            },
            |app, r| {
                app.busy = None;
                match r {
                    Ok((n, dir)) => {
                        app.toast(format!("{n} pictures saved in {}", dir.display()), false);
                        let _ = crate::sys::open(&dir.to_string_lossy());
                    }
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    fn run_ocr(&mut self, id: DocId, lang: String, pages: Vec<usize>, skip_text: bool) {
        let total = pages.len();
        let stop = self.start_busy("Recognising text…", total, true);
        let progress = self.progress_sender();
        let pv = pages.clone();
        self.job(
            move |s| {
                let r = s.edit(id, Some(&pv), |doc| {
                    let mut fonts = pdf::ocr::Fonts::default();
                    let mut words = 0;
                    let mut done_pages = 0;
                    for (k, &p) in pages.iter().enumerate() {
                        progress("Recognising text…".into(), k, total);
                        if stop.load(Ordering::Relaxed) {
                            return Err("Stopped. The document was not changed.".into());
                        }
                        if skip_text && pdf::ocr::has_text(doc, p) {
                            continue;
                        }
                        words += pdf::ocr::ocr_page(doc, p, Some(&lang), &mut fonts)?;
                        done_pages += 1;
                    }
                    Ok((words, done_pages))
                });
                (r, s.summary(id))
            },
            |app, (r, sum)| {
                app.busy = None;
                if let Some(sum) = sum {
                    app.update_summary(sum);
                }
                match r {
                    Ok((0, 0)) => app.toast("Every page already has text; nothing to do.", false),
                    Ok((w, p)) => app.toast(format!("{w} words recognised on {p} pages. The pages can now be searched."), false),
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    fn run_split(&mut self, id: DocId, mode: pdf::organize::SplitMode) {
        if self.demo {
            self.demo_toast();
            return;
        }
        let Some(dir) = self.ask_folder() else { return };
        let name = self.docs.iter().find(|d| d.id == id).map(|d| d.sum.name.clone()).unwrap_or_default();
        let stem = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "part".into());
        self.start_busy("Splitting…", 0, false);
        self.job(
            move |s| {
                let parts = pdf::organize::split(&s.get(id)?.doc, &mode)?;
                let n = parts.len();
                for part in parts {
                    let path = crate::sys::free_name(&dir, &stem, &format!(" - {}", part.suffix), "pdf");
                    App::write_file(&path, &part.bytes)?;
                }
                Ok::<_, String>((n, dir))
            },
            |app, r| {
                app.busy = None;
                match r {
                    Ok((n, dir)) => {
                        app.toast(format!("{n} files saved in {}", dir.display()), false);
                        let _ = crate::sys::open(&dir.to_string_lossy());
                    }
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    fn signature_dialog(&mut self, ui: &mut Ui, s: &mut SigDraft) -> bool {
        let p = pal(ui);
        ui.set_width(540.0);
        title(ui, "Your signature", "Draw it, type it or use a picture. It is saved on this PC for next time.");
        let tabs = ["Draw", "Type", "Picture"];
        let cur = match s.tab {
            SigTab::Draw => 0,
            SigTab::Type => 1,
            SigTab::Picture => 2,
        };
        if let Some(k) = widgets::segmented(ui, &tabs, cur) {
            s.tab = [SigTab::Draw, SigTab::Type, SigTab::Picture][k];
        }
        ui.add_space(6.0);
        let pad_size = vec2(492.0, 164.0);
        match s.tab {
            SigTab::Draw => {
                let (rect, resp) = ui.allocate_exact_size(pad_size, Sense::drag());
                ui.painter().rect(rect, CornerRadius::same(10), Color32::WHITE, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
                ui.painter().hline(rect.x_range().shrink(24.0), rect.bottom() - 34.0, Stroke::new(1.0_f32, Color32::from_gray(200)));
                let to_norm = |q: Pos2| (((q.x - rect.left()) / rect.width()).clamp(0.0, 1.0), ((q.y - rect.top()) / rect.height()).clamp(0.0, 1.0));
                if resp.drag_started() {
                    if let Some(q) = resp.interact_pointer_pos() {
                        s.strokes.push(vec![to_norm(q)]);
                    }
                }
                if resp.dragged() {
                    if let (Some(q), Some(last)) = (resp.interact_pointer_pos(), s.strokes.last_mut()) {
                        last.push(to_norm(q));
                    }
                }
                let col = Color32::from_rgb(s.color[0], s.color[1], s.color[2]);
                for st in &s.strokes {
                    let pts: Vec<Pos2> = st.iter().map(|(x, y)| pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height())).collect();
                    if pts.len() == 1 {
                        ui.painter().circle_filled(pts[0], 1.5, col);
                    } else {
                        ui.painter().add(egui::Shape::line(pts, Stroke::new(2.5_f32, col)));
                    }
                }
                if s.strokes.is_empty() {
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Sign here with the mouse or a pen", super::theme::regular(14.0), Color32::from_gray(160));
                }
                ui.horizontal(|ui| {
                    if widgets::ghost_button(ui, "Clear").clicked() {
                        s.strokes.clear();
                    }
                    color_row(ui, &mut s.color);
                });
            }
            SigTab::Type => {
                widgets::text_field(ui, &mut s.text, "Your name", 492.0);
                ui.horizontal(|ui| {
                    for (k, label) in ["Handwriting 1", "Handwriting 2"].iter().enumerate() {
                        if widgets::radio(ui, s.style as usize == k, label) {
                            s.style = k as u8;
                        }
                    }
                    color_row(ui, &mut s.color);
                });
                ui.label(RichText::new("Typed signatures use the handwriting fonts of Windows (Segoe Script and Ink Free).").size(11.5).color(p.faint));
            }
            SigTab::Picture => {
                ui.horizontal(|ui| {
                    if widgets::ghost_button(ui, &Icon::IMAGE.with("Choose picture…")).clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "bmp", "gif", "webp"]).pick_file() {
                            s.image = Some(f);
                        }
                    }
                    if let Some(f) = &s.image {
                        ui.label(RichText::new(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).color(p.muted));
                    }
                });
                ui.label(RichText::new("A PNG with a transparent background looks best.").size(11.5).color(p.faint));
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(200.0).hint_text("e.g. Full signature, Initials"));
        });
        ui.add_space(10.0);
        let ready = match s.tab {
            SigTab::Draw => s.strokes.iter().any(|x| x.len() > 1),
            SigTab::Type => !s.text.trim().is_empty(),
            SigTab::Picture => s.image.is_some(),
        };
        let mut out = true;
        widgets::button_row(ui, |ui| {
            if widgets::primary_button(ui, "Save signature", ready).clicked() {
                let mut sig = SavedSignature { name: if s.name.trim().is_empty() { format!("Signature {}", self.settings.signatures.len() + 1) } else { s.name.trim().to_string() }, color: s.color, ..Default::default() };
                match s.tab {
                    SigTab::Draw => {
                        // Trim to the drawn area and keep its proportions.
                        let pts = s.strokes.iter().flatten();
                        let (mut x0, mut y0, mut x1, mut y1) = (1.0f32, 1.0f32, 0.0f32, 0.0f32);
                        for &(x, y) in pts {
                            x0 = x0.min(x);
                            y0 = y0.min(y);
                            x1 = x1.max(x);
                            y1 = y1.max(y);
                        }
                        let (w, h) = (((x1 - x0) * pad_size.x).max(1.0), ((y1 - y0) * pad_size.y).max(1.0));
                        sig.aspect = w / h;
                        sig.strokes = s.strokes.iter().filter(|st| !st.is_empty()).map(|st| st.iter().map(|&(x, y)| ((x - x0) * pad_size.x / w, (y - y0) * pad_size.y / h)).collect()).collect();
                    }
                    SigTab::Type => {
                        sig.text = s.text.trim().to_string();
                        sig.text_style = s.style;
                    }
                    SigTab::Picture => {
                        // Keep a copy, so the signature still works if the file moves.
                        let src = s.image.clone().unwrap_or_default();
                        let dir = crate::settings::app_dir().join("signatures");
                        let _ = std::fs::create_dir_all(&dir);
                        let dest = dir.join(format!("signature-{}.png", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
                        let saved = if self.demo { None } else { image::open(&src).ok().and_then(|im| im.save(&dest).ok().map(|_| dest.clone())) };
                        sig.image = Some(saved.unwrap_or(src));
                    }
                }
                self.settings.signatures.push(sig);
                self.sig_choice = self.settings.signatures.len() - 1;
                if let Some(d) = self.current_mut() {
                    d.set_tool(Tool::Signature);
                }
                self.toast("Signature saved. Click on the page to place it.", false);
                out = false;
            }
            if widgets::ghost_button(ui, "Cancel").clicked() {
                out = false;
            }
        });
        if !self.settings.signatures.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Saved signatures").size(12.0).color(p.muted));
            let mut remove = None;
            for (k, sg) in self.settings.signatures.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(&sg.name);
                    if ui.small_button("Remove").clicked() {
                        remove = Some(k);
                    }
                });
            }
            if let Some(k) = remove {
                self.settings.signatures.remove(k);
                self.sig_choice = 0;
            }
        }
        out
    }

    fn digsign_dialog(&mut self, ui: &mut Ui, s: &mut DigSignDraft) -> bool {
        let p = pal(ui);
        ui.set_width(540.0);
        title(ui, "Sign with a certificate", "A digital signature (PAdES) that shows who signed and that nothing changed afterwards.");
        let i = self.active;
        let Some(d) = self.docs.get(i) else { return false };
        let (id, page, geom, encrypted, name) = (d.id, d.page, d.geom(d.page), d.sum.encrypted, d.sum.name.clone());
        if encrypted {
            widgets::note_card(ui, Icon::LOCK, p.warn, "Remove the password first (Tools > Password and permissions); a signature must be added to an unprotected file.");
        }
        ui.horizontal(|ui| {
            if widgets::radio(ui, !s.use_file, &format!("Certificate from Windows ({})", s.certs.len())) {
                s.use_file = false;
            }
            if widgets::radio(ui, s.use_file, "Certificate file (.pfx / .p12)") {
                s.use_file = true;
            }
        });
        if s.use_file {
            ui.horizontal(|ui| {
                if widgets::ghost_button(ui, &Icon::CERT.with("Choose file…")).clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Certificates", &["pfx", "p12"]).pick_file() {
                        s.file = Some(f);
                    }
                }
                if let Some(f) = &s.file {
                    ui.label(RichText::new(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).color(p.muted));
                }
            });
            ui.add(egui::TextEdit::singleline(&mut s.password).password(true).hint_text("Certificate password").desired_width(f32::INFINITY));
            ui.label(RichText::new("The file is only opened in memory; it is not added to Windows.").size(11.5).color(p.faint));
        } else if s.certs.is_empty() {
            widgets::note_card(ui, Icon::INFO, p.info, "Windows has no personal certificate with a private key. Use a .pfx file, or get a signing certificate from your organisation or a certificate authority.");
        } else {
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for (k, c) in s.certs.iter().enumerate() {
                    if widgets::radio_card(ui, s.chosen == k, &c.name, &format!("Issued by {} · valid until {}", c.issuer, c.expires)) {
                        s.chosen = k;
                    }
                }
            });
        }
        ui.add_space(4.0);
        egui::Grid::new("dsfields").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
            ui.label("Reason");
            widgets::text_field(ui, &mut s.reason, "e.g. I approve this document", 400.0);
            ui.end_row();
            ui.label("Place");
            widgets::text_field(ui, &mut s.location, "e.g. Erbil", 400.0);
            ui.end_row();
        });
        widgets::checkbox(ui, &mut s.visible, &format!("Show a signature box on page {} (bottom right)", page + 1));
        if !s.error.is_empty() {
            ui.label(RichText::new(&s.error).color(p.danger).size(12.5));
        }
        ui.label(RichText::new("The signed copy is saved as a new file. Time stamps from a time-stamp server are not added.").size(11.5).color(p.faint));
        ui.add_space(10.0);
        let ready = !encrypted && if s.use_file { s.file.is_some() } else { !s.certs.is_empty() };
        let mut out = true;
        let mut go = false;
        widgets::button_row(ui, |ui| {
            if widgets::primary_button(ui, "Sign and save…", ready).clicked() {
                go = true;
            }
            if widgets::ghost_button(ui, "Cancel").clicked() {
                out = false;
            }
        });
        if go {
            let signer = if s.use_file {
                std::fs::read(s.file.as_ref().unwrap()).map_err(|e| e.to_string()).and_then(|b| digsig::Signer::from_pfx(&b, &s.password))
            } else {
                digsig::Signer::from_store(&s.certs[s.chosen].thumbprint)
            };
            let signer = match signer {
                Ok(sg) => sg,
                Err(e) => {
                    s.error = e;
                    return true;
                }
            };
            let place = if s.visible {
                // A box in the bottom-right corner of the page as shown.
                let (w, h) = (200.0f32, 64.0f32);
                let r = geom.rect_to_page([geom.width - w - 36.0, geom.height - h - 36.0, geom.width - 36.0, geom.height - 36.0]);
                Some((page, r))
            } else {
                None
            };
            let opts = digsig::SignOptions { place, reason: s.reason.clone(), location: s.location.clone(), contact: String::new() };
            let stem = std::path::Path::new(&name).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            let target = if self.demo { None } else { self.ask_save_path(&format!("{stem} (signed).pdf"), "pdf", None) };
            if target.is_none() && !self.demo {
                return true;
            }
            let signer = SendSigner(signer);
            self.start_busy("Signing…", 0, false);
            self.job(
                move |st| {
                    let signer = signer;
                    let bytes = st.bytes(id)?;
                    let signed = digsig::sign(&bytes, &signer.0, &opts)?;
                    if let Some(t) = &target {
                        App::write_file(t, &signed)?;
                    }
                    Ok::<_, String>((signed, target))
                },
                move |app, r| {
                    app.busy = None;
                    match r {
                        Ok((_, Some(path))) => {
                            app.toast("Signed and saved.", false);
                            app.open_path(path, String::new());
                            app.after_open = None;
                        }
                        Ok((bytes, None)) => app.open_bytes(bytes, format!("{stem} (signed).pdf")),
                        Err(e) => app.toast(e, true),
                    }
                },
            );
            return false;
        }
        out
    }
}

/// The certificate handle moves to the engine thread for signing.
struct SendSigner(digsig::Signer);
// SAFETY: `Signer` is already `Send`; the wrapper keeps the move explicit.
unsafe impl Send for SendSigner {}

#[allow(dead_code)]
fn _rect(r: Rect) -> Rect {
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_works_in_the_password_field() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut frame = |events: Vec<egui::Event>| {
            let mut enter = false;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut text).password(true));
                    enter = focus_and_enter(ui, &r);
                });
            });
            enter
        };
        assert!(!frame(vec![]));
        assert!(!frame(vec![egui::Event::Text("secret".into())]));
        let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        assert!(frame(vec![key(true)]));
        assert!(!frame(vec![key(false)]));
        // The field still has the cursor for another try.
        assert!(!frame(vec![egui::Event::Text("2".into())]));
        assert!(frame(vec![key(true)]));
        assert_eq!(text, "secret2");
    }
}
