//! Home, Merge, Batch, Compare and Settings.

use super::app::{App, Tab};
use super::theme::{pal, regular, semibold, Icon};
use super::{bidi, widgets};
use crate::context_menu::{self, MenuStatus};
use crate::pdf::{self, compare, compress, organize, stamp};
use crate::pdfium::Document;
use crate::settings::{ThemeChoice, ZoomMode};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub struct MergeItem {
    pub path: PathBuf,
    pub pages: String,
    pub count: Option<usize>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct MergeState {
    pub items: Vec<MergeItem>,
    pub bookmarks: bool,

}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BatchOp {
    Compress,
    Watermark,
    PageNumbers,
    Pictures,
    Text,
    Protect,
    Scrub,
    Rotate,
}

impl BatchOp {
    const ALL: [BatchOp; 8] = [BatchOp::Compress, BatchOp::Watermark, BatchOp::PageNumbers, BatchOp::Pictures, BatchOp::Text, BatchOp::Protect, BatchOp::Scrub, BatchOp::Rotate];

    fn label(self) -> &'static str {
        match self {
            BatchOp::Compress => "Compress",
            BatchOp::Watermark => "Watermark",
            BatchOp::PageNumbers => "Page numbers",
            BatchOp::Pictures => "Convert to pictures",
            BatchOp::Text => "Convert to text",
            BatchOp::Protect => "Add a password",
            BatchOp::Scrub => "Remove hidden information",
            BatchOp::Rotate => "Rotate pages",
        }
    }
}

pub struct BatchState {
    pub files: Vec<PathBuf>,
    pub op: BatchOp,
    pub out_dir: Option<PathBuf>,
    pub suffix: String,
    pub results: Vec<(PathBuf, Result<String, String>)>,
    pub running: bool,
    pub preset: compress::Preset,
    pub watermark: String,
    pub password: String,
    pub turns: i32,
    pub dpi: u32,
}

impl Default for BatchState {
    fn default() -> Self {
        BatchState {
            files: Vec::new(),
            op: BatchOp::Compress,
            out_dir: None,
            suffix: "_done".into(),
            results: Vec::new(),
            running: false,
            preset: compress::Preset::Balanced,
            watermark: "CONFIDENTIAL".into(),
            password: String::new(),
            turns: 1,
            dpi: 150,
        }
    }
}

pub struct CompareResult {
    pub pages: Vec<compare::PageDiff>,
    pub page: usize,
    pub overlay: Option<TextureHandle>,
    pub share: f32,
    pub pages_a: usize,
    pub pages_b: usize,
}

#[derive(Default)]
pub struct CompareState {
    pub a: Option<PathBuf>,
    pub b: Option<PathBuf>,
    pub result: Option<CompareResult>,
    pub running: bool,
    pub only_changes: bool,
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn tile(ui: &mut Ui, icon: Icon, color: Color32, title: &str, text: &str, w: f32) -> bool {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 92.0), Sense::click());
    let fill = if resp.hovered() { p.hover } else { p.card };
    ui.painter().rect(rect, CornerRadius::same(12), fill, Stroke::new(1.0_f32, if resp.hovered() { p.tint(color, 0.6) } else { p.border }), StrokeKind::Inside);
    let ic = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(36.0, 36.0));
    ui.painter().rect_filled(ic, CornerRadius::same(9), color.gamma_multiply(0.15));
    ui.painter().text(ic.center(), Align2::CENTER_CENTER, icon.glyph(), regular(17.0), color);
    ui.painter().text(rect.min + vec2(62.0, 16.0), Align2::LEFT_TOP, title, semibold(14.5), p.text);
    let galley = ui.painter().layout(text.to_string(), regular(12.0), p.muted, w - 76.0);
    ui.painter().galley(rect.min + vec2(62.0, 38.0), galley, p.muted);
    resp.clicked()
}

impl App {
    // ----------------------------------------------------------------------------------
    // Home
    // ----------------------------------------------------------------------------------

    pub fn home_page(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let left_w = (ui.available_width() - 320.0).max(520.0);
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    // Open area.
                    let (rect, resp) = ui.allocate_exact_size(vec2(left_w, 150.0), Sense::click());
                    let hover = resp.hovered();
                    ui.painter().rect(rect, CornerRadius::same(16), if hover { p.tint(p.accent, 0.10) } else { p.tint(p.accent, 0.05) }, Stroke::new(1.5_f32, p.tint(p.accent, if hover { 0.7 } else { 0.4 })), StrokeKind::Inside);
                    ui.painter().text(rect.center() - vec2(0.0, 34.0), Align2::CENTER_CENTER, Icon::OPEN.glyph(), regular(30.0), p.accent);
                    ui.painter().text(rect.center() + vec2(0.0, 6.0), Align2::CENTER_CENTER, "Open a PDF", semibold(20.0), p.text);
                    ui.painter().text(rect.center() + vec2(0.0, 34.0), Align2::CENTER_CENTER, "Click, press Ctrl+O, or drop PDFs and pictures anywhere in this window", regular(13.0), p.muted);
                    if resp.clicked() {
                        self.pick_and_open();
                    }
                    ui.add_space(18.0);
                    ui.label(RichText::new("Tools").font(semibold(17.0)));
                    ui.add_space(4.0);
                    let cols = ((left_w + 10.0) / 260.0).floor().max(2.0) as usize;
                    let w = (left_w - (cols as f32 - 1.0) * 10.0) / cols as f32;
                    let tools: [(&str, Icon, Color32, &str, &str); 18] = [
                        ("merge", Icon::MERGE, p.accent, "Merge", "Combine PDFs and pictures into one file"),
                        ("split", Icon::GRID, p.navy, "Split", "By pages, ranges, bookmarks or size"),
                        ("organise", Icon::GRID, p.info, "Organise pages", "Move, rotate, delete, insert and extract"),
                        ("compress", Icon::COMPRESS, p.ok, "Compress", "Smaller files, with the new size shown first"),
                        ("comment", Icon::HIGHLIGHT, p.warn, "Comment", "Highlight, draw, notes, shapes and stamps"),
                        ("sign", Icon::SIGN, p.violet, "Fill & sign", "Fill in forms and add your signature"),
                        ("digsign", Icon::CERT, p.navy, "Digital signature", "Sign with a certificate and check signatures"),
                        ("redact", Icon::REDACT, p.danger, "Redact", "Remove text and pictures for good"),
                        ("security", Icon::LOCK, p.info, "Protect", "AES-256 password and permissions"),
                        ("unlock", Icon::UNLOCK, p.slate, "Remove password", "Unlock a file you have the password for"),
                        ("watermark", Icon::WATERMARK, p.accent, "Watermark", "Text or a logo across the pages"),
                        ("headerfooter", Icon::NUMBERS, p.ok, "Page numbers", "Headers, footers and Bates numbers"),
                        ("images", Icon::IMAGE, p.warn, "Pictures to PDF", "Photos and scans into one PDF"),
                        ("convert", Icon::CONVERT, p.violet, "PDF to pictures", "PNG or JPEG pages, or plain text"),
                        ("office", Icon::DOCUMENT, p.info, "Office to PDF", "Word, Excel and PowerPoint (needs Office or LibreOffice)"),
                        ("ocr", Icon::SCAN, p.ok, "Recognise text", "Make scans searchable with Windows OCR"),
                        ("compare", Icon::COMPARE, p.navy, "Compare", "Text and visual differences between two PDFs"),
                        ("batch", Icon::BATCH, p.slate, "Batch", "One task for many files at once"),
                    ];
                    let mut pick = None;
                    for row in tools.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            for (key, icon, color, t, sub) in row {
                                if tile(ui, *icon, *color, t, sub, w) {
                                    pick = Some(*key);
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }
                    if let Some(k) = pick {
                        match k {
                            "merge" => self.tab = Tab::Merge,
                            "batch" => self.tab = Tab::Batch,
                            "compare" => self.tab = Tab::Compare,
                            k => self.open_dialog(k),
                        }
                    }
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    widgets::card(ui, |ui| {
                        ui.label(RichText::new(Icon::CLOCK.with("Recent")).font(semibold(15.0)));
                        ui.add_space(4.0);
                        if self.settings.recent.is_empty() {
                            ui.label(RichText::new("Files you open appear here.").color(p.muted).size(12.5));
                        }
                        let mut open = None;
                        let mut forget = None;
                        for (k, r) in self.settings.recent.iter().enumerate().take(12) {
                            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(row, 8, p.hover);
                            }
                            ui.painter().text(row.left_center() + vec2(14.0, 0.0), Align2::CENTER_CENTER, Icon::DOCUMENT.glyph(), regular(14.0), p.accent);
                            let name = file_name(&r.path);
                            widgets::text_in(ui, Rect::from_min_max(row.min + vec2(30.0, 3.0), pos2(row.right() - 6.0, row.top() + 22.0)), &name, regular(13.5), p.text);
                            let dir = r.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                            widgets::text_in(ui, Rect::from_min_max(row.min + vec2(30.0, 22.0), pos2(row.right() - 6.0, row.bottom() - 2.0)), &dir, regular(11.5), p.faint);
                            let resp = resp.on_hover_text(r.path.display().to_string());
                            if resp.clicked() {
                                open = Some(r.path.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Remove from the list").clicked() {
                                    forget = Some(k);
                                    ui.close_menu();
                                }
                            });
                        }
                        if let Some(k) = forget {
                            self.settings.recent.remove(k);
                        }
                        if let Some(pth) = open {
                            if pth.exists() {
                                self.open_path(pth, String::new());
                            } else {
                                self.toast(format!("{} is no longer there.", pth.display()), true);
                            }
                        }
                    });
                    ui.add_space(10.0);
                    widgets::card(ui, |ui| {
                        ui.label(RichText::new(Icon::SHIELD.with("Private by design")).font(semibold(15.0)));
                        ui.add(egui::Label::new(RichText::new("Everything happens on this PC. No uploads, no account, no tracking. Redaction really removes content, and it is checked afterwards.").size(12.5).color(p.muted)).wrap());
                    });
                });
            });
        });
    }

    // ----------------------------------------------------------------------------------
    // Merge
    // ----------------------------------------------------------------------------------

    pub fn merge_pick(&mut self) {
        if let Some(files) = rfd::FileDialog::new().add_filter("PDFs and pictures", &["pdf", "png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]).pick_files() {
            self.merge_add(files);
        }
    }

    pub fn merge_add(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if !(App::is_pdf(&f) || App::is_image(&f)) {
                self.toast(format!("{} is not a PDF or a picture.", file_name(&f)), true);
                continue;
            }
            self.merge.items.push(MergeItem { path: f.clone(), pages: String::new(), count: None, error: None });
            let path = f.clone();
            self.job(
                move |_s| {
                    if App::is_image(&path) {
                        return Ok(1);
                    }
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    Document::open(bytes, "").map(|d| d.page_count()).map_err(|e| e.to_string())
                },
                move |app, r| {
                    if let Some(it) = app.merge.items.iter_mut().find(|i| i.path == f && i.count.is_none() && i.error.is_none()) {
                        match r {
                            Ok(n) => it.count = Some(n),
                            Err(e) => it.error = Some(e),
                        }
                    }
                },
            );
        }
    }

    pub fn merge_page(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let n = self.merge.items.len();
        let mut add = false;
        App::page_header(ui, "Merge", "PDFs and pictures become one PDF, in this order.", |ui| {
            add = widgets::ghost_button(ui, &Icon::ADD.with("Add files…")).clicked();
        });
        if add {
            self.merge_pick();
        }
        if n == 0 {
            widgets::empty_state(ui, Icon::MERGE, p.accent, "Nothing to merge yet", "Add files with the button above, drop them here, or select PDFs in Explorer and choose \"Merge with PDFKitForge\".");
            return;
        }
        let mut remove = None;
        let mut swap: Option<(usize, usize)> = None;
        let list_h = (ui.available_height() - 110.0).max(120.0);
        egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
            for (k, it) in self.merge.items.iter_mut().enumerate().take(n) {
                Frame::new().fill(p.card).stroke(Stroke::new(1.0_f32, p.border)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}", k + 1)).font(semibold(14.0)).color(p.faint));
                        ui.label(RichText::new(if App::is_image(&it.path) { Icon::IMAGE.glyph() } else { Icon::DOCUMENT.glyph() }).color(p.accent));
                        ui.vertical(|ui| {
                            bidi::label(ui, &file_name(&it.path), 14.0, false, p.text);
                            let sub = match (&it.count, &it.error) {
                                (_, Some(e)) => e.clone(),
                                (Some(c), _) => if *c == 1 { "1 page".to_string() } else { format!("{c} pages") },
                                _ => "Reading…".into(),
                            };
                            ui.label(RichText::new(sub).size(12.0).color(if it.error.is_some() { p.danger } else { p.muted }));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::icon_button(ui, Icon::CLOSE, "Remove").clicked() {
                                remove = Some(k);
                            }
                            if k + 1 < n && widgets::icon_button(ui, Icon::DOWN, "Move down").clicked() {
                                swap = Some((k, k + 1));
                            }
                            if k > 0 && widgets::icon_button(ui, Icon::UP, "Move up").clicked() {
                                swap = Some((k, k - 1));
                            }
                            if !App::is_image(&it.path) {
                                ui.add(egui::TextEdit::singleline(&mut it.pages).desired_width(110.0).hint_text("all pages"));
                                ui.label(RichText::new("Pages").size(12.0).color(p.muted));
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });
        if let Some(k) = remove {
            self.merge.items.remove(k);
        }
        if let Some((a, b)) = swap {
            self.merge.items.swap(a, b);
        }
        ui.add_space(8.0);
        let total: usize = self.merge.items.iter().map(|i| i.count.unwrap_or(0)).sum();
        let bad = self.merge.items.iter().any(|i| i.error.is_some());
        ui.horizontal(|ui| {
            widgets::checkbox(ui, &mut self.merge.bookmarks, "Add a bookmark for each file");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::primary_button(ui, &Icon::MERGE.with("Merge"), !bad && !self.merge.items.is_empty()).clicked() {
                    self.run_merge();
                }
                if widgets::ghost_button(ui, "Clear").clicked() {
                    self.merge.items.clear();
                }
                ui.label(RichText::new(format!("{} files, about {total} pages", self.merge.items.len())).color(p.muted));
            });
        });
        if bad {
            ui.label(RichText::new("Remove the files that cannot be read (protected files: open them, remove the password, save, then add them).").size(12.0).color(p.danger));
        }
    }

    fn run_merge(&mut self) {
        let mut items = Vec::new();
        for it in &self.merge.items {
            let pages = if it.pages.trim().is_empty() {
                Vec::new()
            } else {
                match pdf::ranges::parse(&it.pages, it.count.unwrap_or(0)) {
                    Ok(v) => v,
                    Err(e) => {
                        self.toast(format!("{}: {e}", file_name(&it.path)), true);
                        return;
                    }
                }
            };
            items.push((it.path.clone(), pages));
        }
        let target = if self.demo { None } else { self.ask_save_path("Merged.pdf", "pdf", None) };
        if target.is_none() && !self.demo {
            return;
        }
        let bookmarks = self.merge.bookmarks;
        self.start_busy("Merging…", 0, false);
        self.job(
            move |_s| {
                let mut sources = Vec::new();
                for (path, pages) in items {
                    let bytes = if App::is_image(&path) {
                        organize::images_to_pdf(std::slice::from_ref(&path), organize::ImagePage::FitImage, 0.0)?
                    } else {
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?
                    };
                    let label = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    sources.push(organize::Source { bytes, password: String::new(), label, pages });
                }
                let out = organize::merge(sources, bookmarks)?;
                if let Some(t) = &target {
                    App::write_file(t, &out)?;
                }
                Ok::<_, String>((out, target))
            },
            |app, r| {
                app.busy = None;
                match r {
                    Ok((_, Some(path))) => {
                        app.toast("Merged and saved.", false);
                        app.open_path(path, String::new());
                    }
                    Ok((bytes, None)) => app.open_bytes(bytes, "Merged.pdf".into()),
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    // ----------------------------------------------------------------------------------
    // Batch
    // ----------------------------------------------------------------------------------

    pub fn batch_add(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if f.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&f) {
                    for e in rd.flatten() {
                        if App::is_pdf(&e.path()) {
                            self.batch.files.push(e.path());
                        }
                    }
                }
            } else if App::is_pdf(&f) {
                self.batch.files.push(f);
            }
        }
        self.batch.files.dedup();
        self.batch.results.clear();
    }

    pub fn batch_page(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let mut add = false;
        App::page_header(ui, "Batch", "Run one task on many PDFs. The originals are never changed.", |ui| {
            add = widgets::ghost_button(ui, &Icon::ADD.with("Add files…")).clicked();
        });
        if add {
            if let Some(f) = rfd::FileDialog::new().add_filter("PDF documents", &["pdf"]).pick_files() {
                self.batch_add(f);
            }
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(330.0);
                widgets::card(ui, |ui| {
                    ui.label(RichText::new("Task").font(semibold(14.0)));
                    for op in BatchOp::ALL {
                        if widgets::radio(ui, self.batch.op == op, op.label()) {
                            self.batch.op = op;
                        }
                    }
                    ui.add_space(4.0);
                    match self.batch.op {
                        BatchOp::Compress => {
                            for (pr, t) in [(compress::Preset::Light, "Light"), (compress::Preset::Balanced, "Balanced"), (compress::Preset::Strong, "Smallest")] {
                                if widgets::radio(ui, self.batch.preset == pr, t) {
                                    self.batch.preset = pr;
                                }
                            }
                        }
                        BatchOp::Watermark => {
                            widgets::text_field(ui, &mut self.batch.watermark, "Watermark text", 290.0);
                        }
                        BatchOp::Protect => {
                            ui.add(egui::TextEdit::singleline(&mut self.batch.password).password(true).hint_text("Password to open").desired_width(290.0));
                        }
                        BatchOp::Rotate => {
                            ui.horizontal(|ui| {
                                for (t, l) in [(1, "Right"), (2, "Upside down"), (3, "Left")] {
                                    if widgets::radio(ui, self.batch.turns == t, l) {
                                        self.batch.turns = t;
                                    }
                                }
                            });
                        }
                        BatchOp::Pictures => {
                            ui.horizontal(|ui| {
                                for v in [72u32, 150, 300] {
                                    if widgets::radio(ui, self.batch.dpi == v, &format!("{v} dpi")) {
                                        self.batch.dpi = v;
                                    }
                                }
                            });
                        }
                        _ => {}
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("Save to").font(semibold(14.0)));
                    let where_ = self.batch.out_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "Next to each file".into());
                    ui.add(egui::Label::new(RichText::new(where_).size(12.5).color(p.muted)).truncate());
                    ui.horizontal(|ui| {
                        if widgets::ghost_button(ui, "Choose folder…").clicked() {
                            self.batch.out_dir = self.ask_folder();
                        }
                        if self.batch.out_dir.is_some() && widgets::ghost_button(ui, "Next to files").clicked() {
                            self.batch.out_dir = None;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Name ending").size(12.5));
                        ui.add(egui::TextEdit::singleline(&mut self.batch.suffix).desired_width(100.0));
                    });
                    ui.add_space(8.0);
                    let ready = !self.batch.files.is_empty() && !self.batch.running && !(self.batch.op == BatchOp::Protect && self.batch.password.is_empty());
                    if widgets::primary_button(ui, &format!("Run on {} files", self.batch.files.len()), ready).clicked() {
                        self.run_batch();
                    }
                });
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                if self.batch.files.is_empty() {
                    widgets::empty_state(ui, Icon::BATCH, p.slate, "No files yet", "Add PDFs or a folder with the button above, or drop them here.");
                    return;
                }
                let mut remove = None;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (k, f) in self.batch.files.iter().enumerate() {
                        let res = self.batch.results.iter().find(|(p2, _)| p2 == f).map(|(_, r)| r.clone());
                        ui.horizontal(|ui| {
                            let (icon, color) = match &res {
                                Some(Ok(_)) => (Icon::DONE, p.ok),
                                Some(Err(_)) => (Icon::ERROR, p.danger),
                                None => (Icon::DOCUMENT, p.faint),
                            };
                            ui.label(RichText::new(icon.glyph()).color(color));
                            ui.vertical(|ui| {
                                bidi::label(ui, &file_name(f), 13.5, false, p.text);
                                match &res {
                                    Some(Ok(m)) | Some(Err(m)) => {
                                        ui.label(RichText::new(m).size(12.0).color(if matches!(res, Some(Err(_))) { p.danger } else { p.muted }));
                                    }
                                    None => {
                                        ui.label(RichText::new(f.parent().map(|d| d.display().to_string()).unwrap_or_default()).size(11.5).color(p.faint));
                                    }
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.batch.running && widgets::icon_button(ui, Icon::CLOSE, "Remove").clicked() {
                                    remove = Some(k);
                                }
                            });
                        });
                        widgets::divider(ui);
                    }
                });
                if let Some(k) = remove {
                    self.batch.files.remove(k);
                }
            });
        });
    }

    fn run_batch(&mut self) {
        if self.demo {
            self.demo_toast();
            return;
        }
        self.batch.running = true;
        self.batch.results.clear();
        let total = self.batch.files.len();
        let stop = self.start_busy(format!("{}…", self.batch.op.label()), total, true);
        for (k, f) in self.batch.files.clone().into_iter().enumerate() {
            let op = self.batch.op;
            let preset = self.batch.preset;
            let wm = self.batch.watermark.clone();
            let pw = self.batch.password.clone();
            let turns = self.batch.turns;
            let dpi = self.batch.dpi;
            let suffix = self.batch.suffix.clone();
            let out_dir = self.batch.out_dir.clone();
            let (stop, stop2) = (stop.clone(), stop.clone());
            self.job(
                move |_s| {
                    let r = pdf::guarded("Working", || -> Result<String, String> {
                        if stop.load(Ordering::Relaxed) {
                            return Err("Not done: stopped.".into());
                        }
                        let bytes = std::fs::read(&f).map_err(|e| e.to_string())?;
                        let dir = out_dir.clone().unwrap_or_else(|| f.parent().map(|d| d.to_path_buf()).unwrap_or_default());
                        let stem = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        let save = |b: &[u8]| -> Result<String, String> {
                            let path = crate::sys::free_name(&dir, &stem, &suffix, "pdf");
                            App::write_file(&path, b)?;
                            Ok(format!("Saved {}", file_name(&path)))
                        };
                        let plain = || -> Result<Vec<u8>, String> {
                            let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                            d.save(true)
                        };
                        match op {
                            BatchOp::Compress => {
                                let o = compress::compress(&plain()?, &preset.options())?;
                                let msg = save(&o.bytes)?;
                                Ok(format!("{msg} ({} → {})", pdf::human_size(o.before), pdf::human_size(o.after)))
                            }
                            BatchOp::Watermark => {
                                let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                                let n = d.page_count();
                                stamp::watermark(&d, &(0..n).collect::<Vec<_>>(), &stamp::Watermark { text: wm.clone(), ..Default::default() })?;
                                save(&d.save(false)?)
                            }
                            BatchOp::PageNumbers => {
                                let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                                let n = d.page_count();
                                stamp::header_footer(&d, &(0..n).collect::<Vec<_>>(), &stamp::Marks::default())?;
                                save(&d.save(false)?)
                            }
                            BatchOp::Pictures => {
                                let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                                let n = d.page_count();
                                let sub = dir.join(format!("{stem}{suffix}"));
                                let files = pdf::convert::to_images(&d, &(0..n).collect::<Vec<_>>(), dpi as f32, pdf::convert::ImageFormat::Png, 90, &sub, &stem, |_, _| !stop.load(Ordering::Relaxed))?;
                                Ok(format!("{} pictures in {}", files.len(), file_name(&sub)))
                            }
                            BatchOp::Text => {
                                let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                                let n = d.page_count();
                                let t = pdf::convert::to_text(&d, &(0..n).collect::<Vec<_>>())?;
                                let path = crate::sys::free_name(&dir, &stem, &suffix, "txt");
                                let mut b = vec![0xEF, 0xBB, 0xBF];
                                b.extend_from_slice(t.as_bytes());
                                crate::sys::write_atomic(&path, &b).map_err(|e| e.to_string())?;
                                Ok(format!("Saved {}", file_name(&path)))
                            }
                            BatchOp::Protect => save(&pdf::security::protect(&plain()?, &pw, "", pdf::security::Allow::default())?),
                            BatchOp::Scrub => save(&pdf::lowlevel::scrub(&plain()?, pdf::lowlevel::Scrub::default())?),
                            BatchOp::Rotate => {
                                let d = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                                let n = d.page_count();
                                organize::rotate(&d, &(0..n).collect::<Vec<_>>(), turns)?;
                                save(&d.save(false)?)
                            }
                        }
                    });
                    (f, r)
                },
                move |app, (f, r)| {
                    app.batch.results.push((f, r));
                    if let Some(b) = &mut app.busy {
                        b.done = k + 1;
                    }
                    if app.batch.results.len() == total {
                        app.busy = None;
                        app.batch.running = false;
                        let bad = app.batch.results.iter().filter(|(_, r)| r.is_err()).count();
                        app.toast(if bad == 0 { format!("All {total} files done.") } else { if stop2.load(Ordering::Relaxed) { format!("Stopped: {} of {total} files done.", total - bad) } else { format!("{} done, {bad} failed.", total - bad) } }, bad > 0);
                    }
                },
            );
        }
    }

    // ----------------------------------------------------------------------------------
    // Compare
    // ----------------------------------------------------------------------------------

    pub fn compare_drop(&mut self, files: Vec<PathBuf>) {
        let pdfs: Vec<PathBuf> = files.into_iter().filter(|f| App::is_pdf(f)).collect();
        match pdfs.len() {
            0 => self.toast("Drop PDF files to compare.", true),
            1 => {
                if self.compare.a.is_none() {
                    self.compare.a = Some(pdfs[0].clone());
                } else {
                    self.compare.b = Some(pdfs[0].clone());
                }
            }
            _ => {
                self.compare.a = Some(pdfs[0].clone());
                self.compare.b = Some(pdfs[1].clone());
            }
        }
        self.compare.result = None;
    }

    pub fn compare_page(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        App::page_header(ui, "Compare", "What changed between two versions of a document.", |_| {});
        ui.horizontal(|ui| {
            for (k, label) in [(0, "Older version"), (1, "Newer version")] {
                let slot = if k == 0 { &mut self.compare.a } else { &mut self.compare.b };
                Frame::new().fill(p.card).stroke(Stroke::new(1.0_f32, p.border)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(330.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(label).size(12.0).color(p.muted));
                        ui.horizontal(|ui| {
                            if widgets::ghost_button(ui, "Choose…").clicked() {
                                if let Some(f) = rfd::FileDialog::new().add_filter("PDF documents", &["pdf"]).pick_file() {
                                    *slot = Some(f);
                                    self.compare.result = None;
                                }
                            }
                            let name = slot.as_ref().map(|f| file_name(f)).unwrap_or_else(|| "Not chosen".into());
                            let r = ui.available_rect_before_wrap();
                            let (rect, _) = ui.allocate_exact_size(vec2(r.width(), 24.0), Sense::hover());
                            widgets::text_in(ui, rect, &name, semibold(13.5), p.text);
                        });
                    });
                });
            }
            let ready = self.compare.a.is_some() && self.compare.b.is_some() && !self.compare.running;
            if widgets::primary_button(ui, &Icon::COMPARE.with("Compare"), ready).clicked() {
                self.run_compare(0);
            }
        });
        ui.add_space(8.0);
        if self.compare.running && self.compare.result.is_none() {
            widgets::busy_state(ui, "Comparing…", "Reading both files");
            return;
        }
        let Some(res) = &self.compare.result else {
            widgets::empty_state(ui, Icon::COMPARE, p.navy, "Choose two PDFs", "Pick an older and a newer version, or drop two PDFs here. Words that were removed show in red, added words in blue, and the page overlay shows where the pages differ.");
            return;
        };
        let changed: Vec<usize> = res.pages.iter().enumerate().filter(|(_, d)| !d.identical()).map(|(k, _)| k).collect();
        let added: usize = res.pages.iter().map(|d| d.added_words).sum();
        let removed: usize = res.pages.iter().map(|d| d.removed_words).sum();
        ui.horizontal(|ui| {
            if changed.is_empty() && res.pages_a == res.pages_b {
                widgets::badge(ui, &Icon::CHECK.with("The text is the same"), p.ok);
            } else {
                widgets::badge(ui, &format!("{} pages changed", changed.len()), p.warn);
                widgets::badge(ui, &format!("{added} words added"), p.info);
                widgets::badge(ui, &format!("{removed} words removed"), p.danger);
            }
            if res.pages_a != res.pages_b {
                widgets::badge(ui, &format!("{} vs {} pages", res.pages_a, res.pages_b), p.violet);
            }
            widgets::checkbox(ui, &mut self.compare.only_changes, "Only changed pages");
        });
        ui.add_space(6.0);
        let mut go = None;
        let cur = res.page;
        ui.horizontal_top(|ui| {
            // Page list.
            ui.vertical(|ui| {
                ui.set_width(130.0);
                egui::ScrollArea::vertical().id_salt("cmp-pages").auto_shrink([false, false]).show(ui, |ui| {
                    for (k, d) in res.pages.iter().enumerate() {
                        if self.compare.only_changes && d.identical() {
                            continue;
                        }
                        let label = if d.identical() { format!("Page {}", k + 1) } else { format!("Page {}  ●", k + 1) };
                        if ui.selectable_label(k == cur, RichText::new(label).color(if d.identical() { p.muted } else { p.warn })).clicked() {
                            go = Some(k);
                        }
                    }
                });
            });
            // Overlay.
            let ov_w = ((ui.available_width() - 16.0) * 0.5).max(260.0);
            ui.vertical(|ui| {
                ui.set_width(ov_w);
                ui.label(RichText::new(format!("Page {}: grey is the same, red only in the older file, blue only in the newer ({} of the page differs)", cur + 1, if res.share > 0.0 && res.share < 0.001 { "under 0.1%".to_string() } else { format!("{:.1}%", res.share * 100.0) })).size(12.0).color(p.muted));
                if let Some(t) = &res.overlay {
                    let size = t.size_vec2();
                    let k = (ov_w / size.x).min((ui.available_height() - 10.0) / size.y);
                    ui.add(egui::Image::new((t.id(), size * k)).corner_radius(4));
                } else {
                    ui.add(egui::Spinner::new());
                }
            });
            // Text.
            ui.vertical(|ui| {
                ui.label(RichText::new("Text").font(semibold(13.5)));
                egui::ScrollArea::vertical().id_salt("cmp-text").auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(d) = res.pages.get(cur) {
                        if d.identical() {
                            ui.label(RichText::new("The text of this page is the same.").color(p.muted));
                        }
                        let mut job = egui::text::LayoutJob::default();
                        for piece in &d.pieces {
                            let (color, bg, strike) = match piece.change {
                                compare::Change::Same => (p.muted, Color32::TRANSPARENT, false),
                                compare::Change::Added => (p.text, p.info.gamma_multiply(0.25), false),
                                compare::Change::Removed => (p.text, p.danger.gamma_multiply(0.25), true),
                            };
                            job.append(
                                &piece.text,
                                0.0,
                                egui::TextFormat {
                                    font_id: regular(13.0),
                                    color,
                                    background: bg,
                                    strikethrough: if strike { Stroke::new(1.0_f32, p.danger) } else { Stroke::NONE },
                                    ..Default::default()
                                },
                            );
                        }
                        job.wrap.max_width = ui.available_width();
                        ui.label(job);
                    }
                });
            });
        });
        if let Some(k) = go {
            self.run_compare(k);
        }
    }

    fn run_compare(&mut self, page: usize) {
        let (Some(a), Some(b)) = (self.compare.a.clone(), self.compare.b.clone()) else { return };
        let need_text = self.compare.result.is_none();
        self.compare.running = true;
        if let Some(r) = &mut self.compare.result {
            r.page = page;
            r.overlay = None;
        }
        let ppp = self.ctx.pixels_per_point();
        let (a2, b2) = (a.clone(), b.clone());
        self.job(
            move |_s| {
                let da = Document::open(std::fs::read(&a).map_err(|e| e.to_string())?, "").map_err(|e| format!("{}: {e}", file_name(&a)))?;
                let db = Document::open(std::fs::read(&b).map_err(|e| e.to_string())?, "").map_err(|e| format!("{}: {e}", file_name(&b)))?;
                let pages = if need_text { Some(compare::diff_documents(&da, &db)) } else { None };
                let (img, share) = compare::overlay(&da, &db, page, 1.1 * ppp)?;
                Ok::<_, String>((pages, img, share, da.page_count(), db.page_count()))
            },
            move |app, r| {
                app.compare.running = false;
                if app.compare.a.as_ref() != Some(&a2) || app.compare.b.as_ref() != Some(&b2) {
                    return; // other files were chosen in the meantime
                }
                match r {
                    Ok((pages, img, share, na, nb)) => {
                        let tex = app.ctx.load_texture("compare", egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.pixels), egui::TextureOptions::LINEAR);
                        match (&mut app.compare.result, pages) {
                            (_, Some(pages)) => app.compare.result = Some(CompareResult { pages, page, overlay: Some(tex), share, pages_a: na, pages_b: nb }),
                            (Some(res), None) => {
                                res.page = page;
                                res.overlay = Some(tex);
                                res.share = share;
                            }
                            (None, None) => {}
                        }
                    }
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    // ----------------------------------------------------------------------------------
    // Settings
    // ----------------------------------------------------------------------------------

    pub fn settings_page(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        App::page_header(ui, "Settings", "Saved on this PC only.", |_| {});
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(760.0);
            widgets::card(ui, |ui| {
                ui.label(RichText::new("Appearance").font(semibold(15.0)));
                let themes = ["System", "Dark", "Light"];
                let cur = match self.settings.theme {
                    ThemeChoice::System => 0,
                    ThemeChoice::Dark => 1,
                    ThemeChoice::Light => 2,
                };
                if let Some(k) = widgets::segmented(ui, &themes, cur) {
                    self.settings.theme = [ThemeChoice::System, ThemeChoice::Dark, ThemeChoice::Light][k];
                }
                widgets::checkbox(ui, &mut self.settings.night, "Night mode: show pages dark");
            });
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                ui.label(RichText::new("Opening documents").font(semibold(15.0)));
                ui.horizontal(|ui| {
                    ui.label("Zoom");
                    for (z, l) in [(ZoomMode::FitWidth, "Fit width"), (ZoomMode::FitPage, "Fit page"), (ZoomMode::Actual, "100%")] {
                        if widgets::radio(ui, self.settings.zoom_mode == z, l) {
                            self.settings.zoom_mode = z;
                        }
                    }
                });
                widgets::checkbox(ui, &mut self.settings.continuous, "Continuous scrolling");
                widgets::checkbox(ui, &mut self.settings.two_pages, "Two pages side by side");
                widgets::checkbox(ui, &mut self.settings.remember_page, "Reopen files at the page where I left off");
                ui.horizontal(|ui| {
                    ui.label("Your name on comments");
                    widgets::text_field(ui, &mut self.settings.author, "Name", 260.0);
                });
            });
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                ui.label(RichText::new("Explorer").font(semibold(15.0)));
                let status = self.menu_status.unwrap_or(MenuStatus::Off);
                ui.horizontal(|ui| {
                    let on = status == MenuStatus::On;
                    let resp = widgets::toggle(ui, on, !self.demo);
                    ui.vertical(|ui| {
                        ui.label("\"Open with PDFKitForge\" and \"Merge with PDFKitForge\" when you right-click PDF files");
                        ui.label(RichText::new(match status {
                            MenuStatus::On => "On. On Windows 11 the entries are under \"Show more options\".",
                            MenuStatus::Off => "Off. Your default PDF program is not changed either way.",
                            MenuStatus::OtherCopy => "Set up for a PDFKitForge in another folder. Switch on to use this copy.",
                        }).size(12.0).color(p.muted));
                    });
                    if resp.clicked() && !self.demo {
                        let r = match std::env::current_exe() {
                            Ok(exe) => {
                                if on {
                                    context_menu::unregister(context_menu::CLASSES)
                                } else {
                                    context_menu::register(context_menu::CLASSES, &exe)
                                }
                            }
                            Err(e) => Err(e.to_string()),
                        };
                        match r {
                            Ok(()) => self.menu_status = std::env::current_exe().ok().map(|exe| context_menu::status(context_menu::CLASSES, &exe)),
                            Err(e) => self.toast(e, true),
                        }
                    }
                });
            });
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                ui.label(RichText::new("Signatures").font(semibold(15.0)));
                if self.settings.signatures.is_empty() {
                    ui.label(RichText::new("No saved signatures.").color(p.muted).size(12.5));
                }
                let mut remove = None;
                for (k, s) in self.settings.signatures.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let kind = if s.image.is_some() { "picture" } else if !s.strokes.is_empty() { "drawn" } else { "typed" };
                        ui.label(format!("{} ({kind})", s.name));
                        if ui.small_button("Remove").clicked() {
                            remove = Some(k);
                        }
                    });
                }
                if let Some(k) = remove {
                    self.settings.signatures.remove(k);
                    self.sig_choice = 0;
                }
                if widgets::ghost_button(ui, &Icon::ADD.with("New signature…")).clicked() {
                    self.dialog = Some(super::dialogs::Dialog::new_signature());
                }
            });
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                ui.label(RichText::new("Recent files").font(semibold(15.0)));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} files in the list", self.settings.recent.len())).color(p.muted).size(12.5));
                    if widgets::ghost_button(ui, "Clear the list").clicked() {
                        self.settings.recent.clear();
                    }
                });
                ui.label(RichText::new(format!("Settings folder: {}", crate::settings::app_dir().display())).size(11.5).color(p.faint));
            });
        });
    }

    /// The standard page header: title, subtitle and right-aligned actions.
    pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, actions: impl FnOnce(&mut Ui)) {
        let p = pal(ui);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 52.0), Layout::left_to_right(Align::Center), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).font(semibold(24.0)));
                ui.label(RichText::new(subtitle).color(p.muted));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), actions);
        });
        ui.add_space(6.0);
    }

    /// Sets up a screenshot / demo view.
    pub fn apply_view(&mut self, view: &str) {
        use super::doc::{SideTab, Tool};
        match view {
            "home" => self.tab = Tab::Home,
            "merge" => self.tab = Tab::Merge,
            "batch" => {
                self.tab = Tab::Batch;
                self.batch.op = BatchOp::Compress;
            }
            "compare" => {
                self.tab = Tab::Compare;
                self.compare.result = None;
                self.compare.only_changes = true;
                self.run_compare(1);
            }
            "settings" => self.tab = Tab::Settings,
            "progress" => {
                self.start_busy("Recognising text…", 24, true);
                self.progress_sender()("Recognising text…".into(), 9, 24);
            }
            "about" => {
                self.tab = Tab::Home;
                self.about_open = true;
            }
            _ => {
                self.tab = Tab::Viewer;
                self.active = 0;
                if let Some(d) = self.docs.get_mut(0) {
                    match view {
                        "annotate" => d.set_tool(Tool::Highlight),
                        "organise" => d.set_tool(Tool::Organise),
                        "redact" => d.set_tool(Tool::Redact),
                        "sign" => d.set_tool(Tool::Signature),
                        "search" => {
                            d.side = SideTab::Search;
                            d.show_side = true;
                            d.search.query = "Erbil".into();
                        }
                        _ => {}
                    }
                }
                let Some(id) = self.docs.first().map(|d| d.id) else { return };
                match view {
                    "night" => self.settings.night = true,
                    "search" => self.run_search(0),
                    "compress" | "watermark" | "security" | "headerfooter" | "convert" | "properties" => self.open_dialog(view),
                    "annotate" => {
                        // Invented comments on the chart page.
                        self.edit(id, Some(vec![1]), "", |doc| {
                            let boxes = {
                                let page = doc.page(1)?;
                                let tp = page.text()?;
                                let chars = tp.chars();
                                let opts = pdf::search::Options::default();
                                let prep = pdf::search::prepare(&chars, &opts);
                                pdf::search::find(&prep, "cut delivery times to two days", &opts).into_iter().flat_map(|(a, b)| pdf::search::rects(&chars, a, b)).collect::<Vec<_>>()
                            };
                            let mut p = doc.page(1)?;
                            pdf::annot::add_markup(&mut p, pdf::annot::Markup::Highlight, &boxes, [255, 214, 0, 255], "Demo reviewer", "")?;
                            pdf::annot::add_shape(&mut p, pdf::annot::Shape::Ellipse, (410.0, 400.0), (520.0, 740.0), [230, 57, 70, 255], 2.5, None, "Demo reviewer")?;
                            pdf::annot::add_note(&mut p, 530.0, 700.0, "Best quarter so far. Add the Q4 numbers to the summary.", [255, 200, 40, 255], "Demo reviewer")?;
                            pdf::annot::add_stamp(&mut p, 450.0, 250.0, "APPROVED", [0x1a, 0x8a, 0x3a], 20.0, "Demo reviewer").map(|_| ())
                        });
                        if let Some(d) = self.docs.get_mut(0) {
                            d.side = SideTab::Comments;
                            d.go_to(1);
                        }
                    }
                    "redact" => {
                        // Mark the invented card number and e-mail on the invoice.
                        self.job(
                            move |s| {
                                let mut marks = Vec::new();
                                if let Ok(data) = s.page_data(id, 0) {
                                    let opts = pdf::search::Options::default();
                                    let prep = pdf::search::prepare(&data.chars, &opts);
                                    for q in ["4111-2222-3333-4444", "@"] {
                                        for (a, b) in pdf::search::find(&prep, q, &opts) {
                                            // The whole word around the match.
                                            let (mut a, mut b) = (a, b);
                                            while a > 0 && !data.chars[a - 1].ch.is_whitespace() {
                                                a -= 1;
                                            }
                                            while b + 1 < data.chars.len() && !data.chars[b + 1].ch.is_whitespace() {
                                                b += 1;
                                            }
                                            marks.extend(pdf::search::rects(&data.chars, a, b).into_iter().map(|r| (0usize, r)));
                                        }
                                    }
                                }
                                marks
                            },
                            move |app, marks| {
                                if let Some(d) = app.docs.iter_mut().find(|d| d.id == id) {
                                    d.marks = marks;
                                }
                            },
                        );
                    }
                    "forms" | "sign" => {
                        self.edit(id, Some(vec![0]), "", |doc| {
                            doc.init_forms();
                            let fields = pdf::forms::fields(doc);
                            for f in fields {
                                match f.name.as_str() {
                                    "full_name" => pdf::forms::set_text(doc, 0, f.annot, "Sara Ahmed")?,
                                    "notes" => pdf::forms::set_text(doc, 0, f.annot, "Available from March. Prefers e-mail.")?,
                                    "agree" => pdf::forms::toggle(doc, 0, f.annot)?,
                                    _ => {}
                                }
                            }
                            Ok(())
                        });
                        if view == "sign" {
                            let sig = crate::settings::SavedSignature { name: "Sara Ahmed".into(), text: "Sara Ahmed".into(), color: [20, 40, 110], ..Default::default() };
                            self.settings.signatures.push(sig.clone());
                            self.place_signature(id, 0, crate::pdfium::PdfRect::new(380.0, 120.0, 560.0, 175.0), false, sig);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}
