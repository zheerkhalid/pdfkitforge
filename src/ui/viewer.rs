//! The document view: tabs, the toolbar with its modes, the side panel
//! (pages, bookmarks, search, comments, signatures), the page canvas, the
//! page organiser and the full-screen presentation.

use super::app::{App, Busy};
use super::dialogs::Dialog;
use super::doc::{self, Action, DocView, Fit, SideTab, Tool};
use super::theme::{pal, pal_ctx, regular, semibold, Icon};
use super::{bidi, widgets};
use crate::engine::TileKey;
use crate::pdf::{self, annot, search, stamp};
use crate::pdfium::{FieldKind, LinkTarget, PdfRect};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    View,
    Comment,
    Edit,
    Sign,
    Redact,
    Pages,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::View, Mode::Comment, Mode::Edit, Mode::Sign, Mode::Redact, Mode::Pages];

    pub fn label(self) -> &'static str {
        match self {
            Mode::View => "View",
            Mode::Comment => "Comment",
            Mode::Edit => "Edit",
            Mode::Sign => "Fill & Sign",
            Mode::Redact => "Redact",
            Mode::Pages => "Pages",
        }
    }

    pub fn of(t: Tool) -> Mode {
        match t {
            Tool::Select | Tool::Hand => Mode::View,
            Tool::Highlight | Tool::Underline | Tool::Strike | Tool::Note | Tool::Pen | Tool::Rect | Tool::Ellipse | Tool::Line | Tool::Arrow | Tool::TextBox | Tool::Stamp => Mode::Comment,
            Tool::AddText | Tool::AddImage | Tool::WhiteOut | Tool::Crop => Mode::Edit,
            Tool::Signature => Mode::Sign,
            Tool::Redact => Mode::Redact,
            Tool::Organise => Mode::Pages,
        }
    }

    fn first_tool(self) -> Tool {
        match self {
            Mode::View => Tool::Select,
            Mode::Comment => Tool::Highlight,
            Mode::Edit => Tool::AddText,
            Mode::Sign => Tool::Select,
            Mode::Redact => Tool::Redact,
            Mode::Pages => Tool::Organise,
        }
    }
}

const SWATCHES: [[u8; 3]; 7] = [[255, 214, 0], [255, 120, 80], [230, 57, 70], [46, 160, 90], [40, 120, 230], [140, 80, 200], [30, 30, 30]];

/// Whether a link from a document may be offered for opening (after the user
/// clicks it and confirms): web pages and e-mail only. Anything else
/// (file:, javascript:, UNC paths, custom protocol handlers) is never handed
/// to Windows.
pub fn openable_link(uri: &str) -> bool {
    let u = uri.trim();
    if u.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = u.to_lowercase();
    let web = (lower.starts_with("http://") || lower.starts_with("https://")) && lower.len() > lower.find("//").unwrap_or(0) + 2;
    web || (lower.starts_with("mailto:") && lower.len() > 7)
}

fn tool_button(ui: &mut Ui, active: bool, tool: Tool) -> bool {
    let p = pal(ui);
    let text = RichText::new(tool.icon().with(tool.label())).size(13.0).color(if active { p.accent } else { p.text });
    let b = egui::Button::new(text)
        .fill(if active { p.accent.gamma_multiply(0.14) } else { Color32::TRANSPARENT })
        .stroke(if active { Stroke::new(1.0_f32, p.accent.gamma_multiply(0.5)) } else { Stroke::NONE })
        .corner_radius(CornerRadius::same(7))
        .min_size(vec2(0.0, 28.0));
    ui.add(b).clicked()
}

fn small_button(ui: &mut Ui, icon: Icon, text: &str) -> egui::Response {
    let p = pal(ui);
    let b = egui::Button::new(RichText::new(icon.with(text)).size(13.0).color(p.text)).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0_f32, p.border)).corner_radius(CornerRadius::same(7)).min_size(vec2(0.0, 28.0));
    ui.add(b)
}

fn swatches(ui: &mut Ui, color: &mut [u8; 3]) {
    for c in SWATCHES {
        let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
        let col = Color32::from_rgb(c[0], c[1], c[2]);
        ui.painter().circle_filled(r.center(), 8.0, col);
        if *color == c {
            ui.painter().circle_stroke(r.center(), 10.0, Stroke::new(2.0_f32, pal(ui).text));
        }
        if resp.clicked() {
            *color = c;
        }
    }
}

impl App {
    pub fn viewer(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        if self.active >= self.docs.len() {
            self.active = 0;
        }
        self.doc_tabs(ctx);
        self.toolbar(ctx);
        self.mode_bar(ctx);
        self.status_bar(ctx);
        let show_side = self.docs[self.active].show_side && self.docs[self.active].tool != Tool::Organise;
        let mut wanted_thumbs: Vec<TileKey> = Vec::new();
        if show_side {
            egui::SidePanel::left("docside")
                .default_width(250.0)
                .width_range(180.0..=420.0)
                .resizable(true)
                .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(10, 10)))
                .show(ctx, |ui| self.side_panel(ui, &mut wanted_thumbs));
        }
        let mut wanted = Vec::new();
        let mut previews = Vec::new();
        let mut actions = Vec::new();
        egui::CentralPanel::default().frame(Frame::new().fill(p.desk)).show(ctx, |ui| {
            if self.docs[self.active].tool == Tool::Organise {
                self.organiser(ui, &mut wanted_thumbs);
            } else {
                let modal = self.dialog.is_some() || self.about_open || self.busy.is_some();
                let night = self.settings.night;
                let App { docs, textures, frame_no, active, .. } = self;
                let d = &mut docs[*active];
                actions = doc::canvas(ui, d, textures, *frame_no, night, &mut wanted, &mut previews, modal);
                if let Some(fe) = &d.field_edit {
                    let _ = fe;
                }
            }
            self.field_editor(ui);
        });
        let mut all = previews;
        all.extend(wanted);
        all.extend(wanted_thumbs);
        self.engine.want(all);
        for a in actions {
            self.do_action(a);
        }
        self.viewer_keys(ctx);
    }

    fn doc_tabs(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let mut close = None;
        egui::TopBottomPanel::top("doctabs").exact_height(40.0).frame(Frame::new().fill(p.rail).inner_margin(Margin { left: 8, right: 8, top: 6, bottom: 0 })).show(ctx, |ui| {
            egui::ScrollArea::horizontal().id_salt("tabs-scroll").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, d) in self.docs.iter().enumerate() {
                        let active = i == self.active;
                        let name = d.sum.name.clone();
                        let w = 200.0f32.min(ui.painter().layout_no_wrap(name.clone(), regular(13.0), p.text).size().x + 56.0).max(110.0);
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
                        let fill = if active { p.bg } else if resp.hovered() { p.hover } else { Color32::TRANSPARENT };
                        ui.painter().rect_filled(rect, CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, fill);
                        if active {
                            ui.painter().hline(rect.x_range().shrink(6.0), rect.top() + 1.0, Stroke::new(2.0_f32, p.accent));
                        }
                        ui.painter().text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, Icon::DOCUMENT.glyph(), regular(13.0), if active { p.accent } else { p.faint });
                        let text_rect = Rect::from_min_max(rect.min + vec2(32.0, 0.0), rect.max - vec2(30.0, 0.0));
                        widgets::text_in(ui, text_rect, &name, if active { semibold(13.0) } else { regular(13.0) }, if active { p.text } else { p.muted });
                        let x_rect = Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), vec2(20.0, 20.0));
                        let x_hover = ui.input(|i| i.pointer.hover_pos()).map(|h| x_rect.contains(h)).unwrap_or(false);
                        if d.sum.dirty && !x_hover {
                            ui.painter().circle_filled(x_rect.center(), 4.0, p.warn);
                        } else {
                            if x_hover {
                                ui.painter().rect_filled(x_rect, 5, p.border);
                            }
                            ui.painter().text(x_rect.center(), Align2::CENTER_CENTER, Icon::CLOSE.glyph(), regular(10.0), p.muted);
                        }
                        let tip = d.sum.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "Not saved yet".into());
                        let resp = resp.on_hover_text(tip);
                        if resp.clicked() {
                            if x_hover {
                                close = Some(i);
                            } else {
                                self.active = i;
                            }
                        }
                        if resp.middle_clicked() {
                            close = Some(i);
                        }
                    }
                    if widgets::icon_button(ui, Icon::ADD, "Open a PDF (Ctrl+O)").clicked() {
                        self.pick_and_open();
                    }
                });
            });
        });
        if let Some(i) = close {
            self.close_doc(i);
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::TopBottomPanel::top("toolbar").exact_height(48.0).frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(10, 0))).show(ctx, |ui| {
            let full = ui.max_rect();
            ui.painter().hline(full.x_range().expand(10.0), full.bottom(), Stroke::new(1.0_f32, p.border));
            ui.horizontal_centered(|ui| {
                let i = self.active;
                if widgets::icon_button(ui, Icon::SIDEBAR, "Show or hide the side panel").clicked() {
                    self.docs[i].show_side = !self.docs[i].show_side;
                    self.settings.show_sidebar = self.docs[i].show_side;
                }
                let mode = Mode::of(self.docs[i].tool);
                let labels: Vec<&str> = Mode::ALL.iter().map(|m| m.label()).collect();
                let cur = Mode::ALL.iter().position(|m| *m == mode).unwrap_or(0);
                if let Some(n) = widgets::segmented(ui, &labels, cur) {
                    let m = Mode::ALL[n];
                    self.docs[i].set_tool(m.first_tool());
                    if m == Mode::Sign && self.docs[i].sum.signatures > 0 && self.docs[i].checks.is_none() {
                        self.check_signatures();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if widgets::icon_button(ui, Icon::PRESENT, "Present full screen (F5)").clicked() {
                        self.start_presenting();
                    }
                    let night = self.settings.night;
                    let nb = widgets::icon_button(ui, Icon::MOON, if night { "Night mode is on" } else { "Night mode: dark pages" });
                    if night {
                        ui.painter().rect_stroke(nb.rect, 8, Stroke::new(1.0_f32, p.accent), StrokeKind::Inside);
                    }
                    if nb.clicked() {
                        self.settings.night = !night;
                    }
                    let d = &mut self.docs[i];
                    if widgets::icon_button(ui, Icon::FIT_PAGE, "Fit page").clicked() {
                        d.fit = Fit::Page;
                    }
                    if widgets::icon_button(ui, Icon::FIT_WIDTH, "Fit width").clicked() {
                        d.fit = Fit::Width;
                    }
                    if widgets::icon_button(ui, Icon::ZOOM_IN, "Zoom in (Ctrl +)").clicked() {
                        d.zoom_by(1.25, None);
                    }
                    let pct = format!("{:.0}%", d.zoom * 100.0);
                    ui.menu_button(RichText::new(pct).size(13.0), |ui| {
                        for z in [50, 75, 100, 125, 150, 200, 300, 400] {
                            if ui.button(format!("{z}%")).clicked() {
                                d.fit = Fit::Custom;
                                let k = z as f32 / 100.0 / d.zoom;
                                d.zoom_by(k, None);
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui.button("Fit width").clicked() {
                            d.fit = Fit::Width;
                            ui.close_menu();
                        }
                        if ui.button("Fit page").clicked() {
                            d.fit = Fit::Page;
                            ui.close_menu();
                        }
                        ui.separator();
                        let mut two = d.two_pages;
                        if ui.checkbox(&mut two, "Two pages side by side").changed() {
                            d.two_pages = two;
                        }
                        let mut cont = d.continuous;
                        if ui.checkbox(&mut cont, "Continuous scrolling").changed() {
                            d.continuous = cont;
                            d.go_to(d.page);
                        }
                    });
                    if widgets::icon_button(ui, Icon::ZOOM_OUT, "Zoom out (Ctrl -)").clicked() {
                        d.zoom_by(0.8, None);
                    }
                    ui.add_space(6.0);
                    self.more_menu(ui);
                    if widgets::icon_button(ui, Icon::PRINT, "Print (Ctrl+P)").clicked() {
                        self.print_current();
                    }
                    if widgets::icon_button(ui, Icon::SAVE, "Save (Ctrl+S)").clicked() {
                        self.save(self.active, false);
                    }
                    let (can_redo, can_undo) = (self.docs[i].sum.can_redo, self.docs[i].sum.can_undo);
                    if ui.add_enabled(can_redo, egui::Button::new(RichText::new(Icon::REDO.glyph()).size(15.0)).frame(false).min_size(vec2(32.0, 32.0))).on_hover_text("Redo (Ctrl+Y)").clicked() {
                        self.undo(false);
                    }
                    if ui.add_enabled(can_undo, egui::Button::new(RichText::new(Icon::UNDO.glyph()).size(15.0)).frame(false).min_size(vec2(32.0, 32.0))).on_hover_text("Undo (Ctrl+Z)").clicked() {
                        self.undo(true);
                    }
                });
            });
        });
    }

    fn more_menu(&mut self, ui: &mut Ui) {
        let mut pick: Option<&'static str> = None;
        ui.menu_button(RichText::new(Icon::MORE.with("Tools")).size(13.5), |ui| {
            ui.set_min_width(230.0);
            let items: [(&str, Icon, &str); 17] = [
                ("saveas", Icon::SAVE, "Save as…"),
                ("properties", Icon::PROPERTIES, "Document properties…"),
                ("compress", Icon::COMPRESS, "Compress…"),
                ("security", Icon::LOCK, "Password and permissions…"),
                ("privacy", Icon::HIDE, "Remove hidden information…"),
                ("watermark", Icon::WATERMARK, "Watermark…"),
                ("headerfooter", Icon::NUMBERS, "Header, footer and page numbers…"),
                ("convert", Icon::CONVERT, "Convert to pictures or text…"),
                ("ocr", Icon::SCAN, "Recognise text (OCR)…"),
                ("split", Icon::GRID, "Split…"),
                ("digsign", Icon::CERT, "Sign with a certificate…"),
                ("flatten", Icon::FORM, "Flatten form and comments…"),
                ("exportfields", Icon::EXPORT, "Copy form values"),
                ("compare", Icon::COMPARE, "Compare with another PDF…"),
                ("nup", Icon::TWO_PAGE, "Pages per sheet…"),
                ("explorer", Icon::FOLDER_OPEN, "Show in Explorer"),
                ("close", Icon::CLOSE, "Close (Ctrl+W)"),
            ];
            for (key, icon, label) in items {
                if matches!(key, "watermark" | "digsign" | "explorer") {
                    ui.separator();
                }
                if ui.button(icon.with(label)).clicked() {
                    pick = Some(key);
                    ui.close_menu();
                }
            }
        });
        if let Some(k) = pick {
            self.open_dialog(k);
        }
    }

    fn mode_bar(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let i = self.active;
        let mode = Mode::of(self.docs[i].tool);
        egui::TopBottomPanel::top("modebar").exact_height(42.0).frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(12, 0))).show(ctx, |ui| {
            let full = ui.max_rect();
            ui.painter().hline(full.x_range().expand(12.0), full.bottom(), Stroke::new(1.0_f32, p.border));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let tool = self.docs[i].tool;
                let mut set: Option<Tool> = None;
                let tools: &[Tool] = match mode {
                    Mode::View => &[Tool::Select, Tool::Hand],
                    Mode::Comment => &[Tool::Select, Tool::Highlight, Tool::Underline, Tool::Strike, Tool::Note, Tool::Pen, Tool::Rect, Tool::Ellipse, Tool::Arrow, Tool::Line, Tool::TextBox, Tool::Stamp],
                    Mode::Edit => &[Tool::AddText, Tool::AddImage, Tool::WhiteOut, Tool::Crop],
                    Mode::Sign => &[Tool::Select, Tool::Signature],
                    Mode::Redact => &[Tool::Redact],
                    Mode::Pages => &[],
                };
                if mode == Mode::Comment {
                    // Icons only: there are many.
                    for &t in tools {
                        let active = t == tool;
                        let r = ui.add(
                            egui::Button::new(RichText::new(t.icon().glyph()).size(15.0).color(if active { p.accent } else { p.text }))
                                .fill(if active { p.accent.gamma_multiply(0.14) } else { Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(7))
                                .min_size(vec2(30.0, 28.0)),
                        );
                        if r.on_hover_text(t.label()).clicked() {
                            set = Some(t);
                        }
                    }
                } else {
                    for &t in tools {
                        if tool_button(ui, t == tool, t) {
                            set = Some(t);
                        }
                    }
                }
                if let Some(t) = set {
                    self.docs[i].set_tool(t);
                    if t == Tool::Signature && self.settings.signatures.is_empty() {
                        self.dialog = Some(Dialog::new_signature());
                    }
                }
                ui.add_space(8.0);
                match mode {
                    Mode::View => {
                        let d = &mut self.docs[i];
                        let mut two = d.two_pages;
                        if widgets::checkbox(ui, &mut two, "Two pages").changed() {
                            d.two_pages = two;
                        }
                        let mut cont = d.continuous;
                        if widgets::checkbox(ui, &mut cont, "Continuous").changed() {
                            d.continuous = cont;
                            d.go_to(d.page);
                        }
                    }
                    Mode::Comment => {
                        if matches!(tool, Tool::Stamp) {
                            let names: Vec<&str> = annot::STAMPS.iter().map(|s| s.0).collect();
                            egui::ComboBox::from_id_salt("stamp").selected_text(names[self.stamp.min(names.len() - 1)]).show_ui(ui, |ui| {
                                for (k, n) in names.iter().enumerate() {
                                    ui.selectable_value(&mut self.stamp, k, *n);
                                }
                            });
                        } else if tool != Tool::Select {
                            let mut c = if tool.is_markup() { self.settings.highlight } else { self.tool_color };
                            swatches(ui, &mut c);
                            if tool.is_markup() {
                                self.settings.highlight = c;
                            } else {
                                self.tool_color = c;
                                self.settings.pen = c;
                            }
                            if matches!(tool, Tool::Pen | Tool::Rect | Tool::Ellipse | Tool::Line | Tool::Arrow) {
                                ui.add(egui::Slider::new(&mut self.tool_width, 0.5..=8.0).text("width").max_decimals(1));
                                self.settings.pen_width = self.tool_width;
                            }
                        } else {
                            ui.label(RichText::new(Tool::Select.hint()).color(p.muted).size(12.5));
                        }
                    }
                    Mode::Edit => {
                        if tool == Tool::AddText {
                            swatches(ui, &mut self.tool_color);
                            ui.add(egui::Slider::new(&mut self.text_size, 6.0..=72.0).text("size").max_decimals(0));
                        }
                        ui.add_space(8.0);
                        if small_button(ui, Icon::WATERMARK, "Watermark").clicked() {
                            self.open_dialog("watermark");
                        }
                        if small_button(ui, Icon::NUMBERS, "Header & footer").clicked() {
                            self.open_dialog("headerfooter");
                        }
                    }
                    Mode::Sign => {
                        if !self.settings.signatures.is_empty() {
                            let names: Vec<String> = self.settings.signatures.iter().map(|s| s.name.clone()).collect();
                            let cur = self.sig_choice.min(names.len() - 1);
                            egui::ComboBox::from_id_salt("sigpick").selected_text(&names[cur]).show_ui(ui, |ui| {
                                for (k, n) in names.iter().enumerate() {
                                    ui.selectable_value(&mut self.sig_choice, k, n);
                                }
                            });
                        }
                        if small_button(ui, Icon::ADD, "New signature").clicked() {
                            self.dialog = Some(Dialog::new_signature());
                        }
                        if small_button(ui, Icon::CERT, "Sign with a certificate").clicked() {
                            self.open_dialog("digsign");
                        }
                        if self.docs[i].sum.signatures > 0 && small_button(ui, Icon::SHIELD, "Check signatures").clicked() {
                            self.check_signatures();
                        }
                        if self.docs[i].sum.has_forms {
                            if small_button(ui, Icon::FORM, "Flatten form").clicked() {
                                self.open_dialog("flatten");
                            }
                        }
                    }
                    Mode::Redact => {
                        let n = self.docs[i].marks.len();
                        if small_button(ui, Icon::SEARCH, "Mark text…").clicked() {
                            self.dialog = Some(Dialog::RedactSearch { text: String::new(), whole_word: false });
                        }
                        if ui.add_enabled(n > 0, egui::Button::new(Icon::DELETE.with("Clear marks")).min_size(vec2(0.0, 28.0))).clicked() {
                            self.docs[i].marks.clear();
                            self.docs[i].redact_terms.clear();
                        }
                        if widgets::primary_button(ui, &format!("Apply redaction ({n})"), n > 0).clicked() {
                            self.dialog = Some(Dialog::RedactApply { fill_black: true });
                        }
                    }
                    Mode::Pages => self.organise_bar(ui),
                }
                if mode != Mode::Pages {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hint = self.docs[i].tool.hint();
                        ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(p.faint)).truncate());
                    });
                }
            });
        });
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let i = self.active;
        egui::TopBottomPanel::bottom("status").exact_height(30.0).frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(12, 0))).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let d = &mut self.docs[i];
                let n = d.page_count();
                if widgets::icon_button(ui, Icon::PREV, "Previous page (Page Up)").clicked() && d.page > 0 {
                    let pg = d.page - 1;
                    d.go_to(pg);
                }
                let mut text = (d.page + 1).to_string();
                let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(36.0).horizontal_align(Align::Center).id(egui::Id::new(("pagebox", d.id))));
                if r.changed() {
                    if let Ok(v) = text.trim().parse::<usize>() {
                        if v >= 1 && v <= n {
                            d.go_to(v - 1);
                        }
                    }
                }
                let label = d.sum.labels.get(d.page).filter(|l| !l.is_empty() && **l != (d.page + 1).to_string()).map(|l| format!(" ({l})")).unwrap_or_default();
                ui.label(RichText::new(format!("of {n}{label}")).color(p.muted).size(12.5));
                if widgets::icon_button(ui, Icon::NEXT, "Next page (Page Down)").clicked() && d.page + 1 < n {
                    let pg = d.page + 1;
                    d.go_to(pg);
                }
                ui.add_space(10.0);
                if let Some(g) = d.sum.pages.get(d.page) {
                    ui.label(RichText::new(format!("{:.0} × {:.0} mm", g.width / 72.0 * 25.4, g.height / 72.0 * 25.4)).color(p.faint).size(12.0));
                }
                if d.sum.encrypted {
                    ui.add_space(6.0);
                    widgets::badge(ui, &Icon::LOCK.with("Protected"), p.info).on_hover_text("This file has a password or permissions. Saving keeps them.");
                }
                if d.sum.has_forms {
                    widgets::badge(ui, &Icon::FORM.with("Form"), p.violet).on_hover_text("Click the fields to fill them in.");
                }
                if d.sum.signatures > 0 {
                    widgets::badge(ui, &Icon::CERT.with(&format!("Signed ({})", d.sum.signatures)), p.ok);
                }
                let path = d.sum.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "New document (not saved yet)".into());
                let room = ui.available_rect_before_wrap();
                let w = ui.painter().layout_no_wrap(path.clone(), regular(12.0), p.faint).size().x.min(room.width() - 12.0).max(0.0);
                let r = Rect::from_min_max(pos2(room.right() - w, room.top()), room.max);
                widgets::text_in(ui, r, &path, regular(12.0), p.faint);
            });
        });
    }

    fn viewer_keys(&mut self, ctx: &egui::Context) {
        if self.modal_open() || ctx.wants_keyboard_input() {
            return;
        }
        let i = self.active;
        let (pgdn, pgup, home, end, plus, minus, zero, copy, del, f5, sel_all) = ctx.input(|inp| {
            let c = inp.modifiers.command;
            (
                inp.key_pressed(egui::Key::PageDown) || (inp.key_pressed(egui::Key::ArrowRight) && !self.docs[i].continuous),
                inp.key_pressed(egui::Key::PageUp) || (inp.key_pressed(egui::Key::ArrowLeft) && !self.docs[i].continuous),
                inp.key_pressed(egui::Key::Home) && c,
                inp.key_pressed(egui::Key::End) && c,
                c && (inp.key_pressed(egui::Key::Plus) || inp.key_pressed(egui::Key::Equals)),
                c && inp.key_pressed(egui::Key::Minus),
                c && inp.key_pressed(egui::Key::Num0),
                inp.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                inp.key_pressed(egui::Key::Delete),
                inp.key_pressed(egui::Key::F5),
                c && inp.key_pressed(egui::Key::A),
            )
        });
        let d = &mut self.docs[i];
        let n = d.page_count();
        if pgdn && d.page + 1 < n {
            let step = if d.two_pages && !d.continuous { 2 } else { 1 };
            let pg = (d.page + step).min(n - 1);
            d.go_to(pg);
        }
        if pgup && d.page > 0 {
            let step = if d.two_pages && !d.continuous { 2 } else { 1 };
            let pg = d.page.saturating_sub(step);
            d.go_to(pg);
        }
        if home {
            d.go_to(0);
        }
        if end {
            d.go_to(n.saturating_sub(1));
        }
        if plus {
            d.zoom_by(1.25, None);
        }
        if minus {
            d.zoom_by(0.8, None);
        }
        if zero {
            d.fit = Fit::Width;
        }
        if copy {
            if let Some(t) = d.selected_text() {
                ctx.copy_text(t);
            }
        }
        if f5 {
            self.start_presenting();
        }
        if sel_all && self.docs[i].tool == Tool::Organise {
            let d = &mut self.docs[i];
            d.org_sel = (0..n).collect();
        }
        if del {
            let d = &self.docs[i];
            if d.tool == Tool::Organise && !d.org_sel.is_empty() {
                let pages: Vec<usize> = d.org_sel.iter().copied().collect();
                self.delete_pages(pages);
            } else if let Some((page, index)) = d.annot_sel {
                let id = d.id;
                self.edit(id, Some(vec![page]), "Comment deleted.", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::delete(&mut p, index)
                });
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // Side panel
    // ----------------------------------------------------------------------------------

    fn side_panel(&mut self, ui: &mut Ui, wanted: &mut Vec<TileKey>) {
        let p = pal(ui);
        let i = self.active;
        let has_sigs = self.docs[i].sum.signatures > 0;
        let mut tabs = vec![(SideTab::Pages, Icon::GRID, "Pages"), (SideTab::Outline, Icon::BOOKMARK, "Bookmarks"), (SideTab::Search, Icon::SEARCH, "Search"), (SideTab::Comments, Icon::COMMENT, "Comments")];
        if has_sigs {
            tabs.push((SideTab::Signatures, Icon::CERT, "Signatures"));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (t, icon, label) in &tabs {
                let active = self.docs[i].side == *t;
                let r = ui.add(
                    egui::Button::new(RichText::new(icon.glyph()).size(15.0).color(if active { p.accent } else { p.muted }))
                        .fill(if active { p.selected } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .min_size(vec2(36.0, 30.0)),
                );
                if r.on_hover_text(*label).clicked() {
                    self.docs[i].side = *t;
                    if *t == SideTab::Signatures && self.docs[i].checks.is_none() {
                        self.check_signatures();
                    }
                }
            }
        });
        ui.add_space(4.0);
        widgets::divider(ui);
        ui.add_space(6.0);
        match self.docs[i].side {
            SideTab::Pages => self.side_pages(ui, wanted),
            SideTab::Outline => self.side_outline(ui),
            SideTab::Search => self.side_search(ui),
            SideTab::Comments => self.side_comments(ui),
            SideTab::Signatures => self.side_signatures(ui),
        }
    }

    fn side_pages(&mut self, ui: &mut Ui, wanted: &mut Vec<TileKey>) {
        let p = pal(ui);
        let night = self.settings.night;
        let App { docs, textures, frame_no, active, .. } = self;
        let d = &mut docs[*active];
        let n = d.page_count();
        let w = (ui.available_width() - 40.0).clamp(80.0, 200.0);
        let heights: Vec<f32> = d.sum.pages.iter().map(|g| w * g.height / g.width.max(1.0) + 30.0).collect();
        let row_h = heights.iter().copied().fold(0.0f32, f32::max).max(60.0);
        egui::ScrollArea::vertical().id_salt(("thumbs", d.id)).auto_shrink([false, false]).show_rows(ui, row_h, n, |ui, range| {
            for k in range {
                let g = d.sum.pages[k];
                let h = w * g.height / g.width.max(1.0);
                let (cell, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                let rect = Rect::from_min_size(pos2(cell.center().x - w / 2.0, cell.top() + 6.0 + (row_h - 30.0 - h) / 2.0), vec2(w, h));
                if k == d.page {
                    ui.painter().rect_filled(cell.shrink2(vec2(4.0, 1.0)), 8, p.selected);
                } else if resp.hovered() {
                    ui.painter().rect_filled(cell.shrink2(vec2(4.0, 1.0)), 8, p.hover);
                }
                doc::paint_thumb(ui, textures, *frame_no, d.id, k, d.version(k), &g, rect, night, wanted);
                if k == d.page {
                    ui.painter().rect_stroke(rect.expand(2.0), 3, Stroke::new(2.0_f32, p.accent), StrokeKind::Outside);
                }
                let label = d.sum.labels.get(k).filter(|l| !l.is_empty()).cloned().unwrap_or_else(|| (k + 1).to_string());
                ui.painter().text(pos2(cell.center().x, cell.bottom() - 12.0), Align2::CENTER_CENTER, label, regular(12.0), if k == d.page { p.text } else { p.muted });
                if resp.clicked() {
                    d.go_to(k);
                }
            }
        });
    }

    fn side_outline(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let i = self.active;
        if self.docs[i].sum.outline.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(Icon::BOOKMARK.glyph()).size(26.0).color(p.faint));
                ui.label(RichText::new("No bookmarks").color(p.muted));
                ui.add(egui::Label::new(RichText::new("This document has no table of contents.").size(12.0).color(p.faint)).wrap());
            });
            return;
        }
        let outline = self.docs[i].sum.outline.clone();
        let mut go: Option<(usize, Option<f32>)> = None;
        egui::ScrollArea::vertical().id_salt("outline").auto_shrink([false, false]).show(ui, |ui| {
            fn walk(ui: &mut Ui, items: &[crate::pdfium::Outline], path: &mut Vec<usize>, d: &mut DocView, go: &mut Option<(usize, Option<f32>)>, depth: usize) {
                let p = pal(ui);
                for (k, it) in items.iter().enumerate() {
                    path.push(k);
                    let key = doc::outline_key(path);
                    let open = d.outline_open.contains(&key) || (depth == 0 && items.len() < 4);
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                    let is_cur = it.page == Some(d.page);
                    if resp.hovered() {
                        ui.painter().rect_filled(row, 6, p.hover);
                    }
                    let x = row.left() + 4.0 + depth as f32 * 14.0;
                    if !it.children.is_empty() {
                        let arrow = Rect::from_min_size(pos2(x, row.top()), vec2(16.0, row.height()));
                        ui.painter().text(arrow.center(), Align2::CENTER_CENTER, if open { Icon::CHEVRON_DOWN.glyph() } else { Icon::CHEVRON_RIGHT.glyph() }, regular(10.0), p.muted);
                        if resp.clicked() && ui.input(|i| i.pointer.interact_pos()).map(|q| arrow.contains(q)).unwrap_or(false) {
                            if open {
                                d.outline_open.remove(&key);
                            } else {
                                d.outline_open.insert(key.clone());
                            }
                            path.pop();
                            continue;
                        }
                    }
                    let tr = Rect::from_min_max(pos2(x + 18.0, row.top()), row.max - vec2(30.0, 0.0));
                    widgets::text_in(ui, tr, &it.title, if is_cur { semibold(13.0) } else { regular(13.0) }, if is_cur { p.accent } else { p.text });
                    if let Some(pg) = it.page {
                        ui.painter().text(row.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER, (pg + 1).to_string(), regular(11.5), p.faint);
                    }
                    if resp.clicked() {
                        if let Some(pg) = it.page {
                            *go = Some((pg, it.y));
                        }
                    }
                    if open && !it.children.is_empty() {
                        walk(ui, &it.children, path, d, go, depth + 1);
                    }
                    path.pop();
                }
            }
            let d = &mut self.docs[i];
            walk(ui, &outline, &mut Vec::new(), d, &mut go, 0);
        });
        if let Some((pg, y)) = go {
            let d = &mut self.docs[i];
            let g = d.geom(pg);
            let dy = y.map(|y| g.to_display(g.bbox.left, y).1).unwrap_or(0.0).max(0.0);
            d.page = pg;
            d.pending_scroll = Some((pg, dy));
        }
    }

    fn side_search(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let i = self.active;
        let mut run = false;
        {
            let d = &mut self.docs[i];
            let r = widgets::text_field(ui, &mut d.search.query, "Search this document", ui.available_width());
            if d.focus_search {
                r.request_focus();
                d.focus_search = false;
            }
            if r.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter)) {
                if d.search.searched == d.search.query && !d.search.hits.is_empty() {
                    d.search.current = (d.search.current + 1) % d.search.hits.len();
                    let (pg, _, _) = d.search.hits[d.search.current];
                    d.go_to(pg);
                    r.request_focus();
                } else {
                    run = true;
                }
            }
            ui.horizontal_wrapped(|ui| {
                let mut mc = d.search.opts.match_case;
                if widgets::checkbox(ui, &mut mc, "Match case").changed() {
                    d.search.opts.match_case = mc;
                    run = true;
                }
                let mut ww = d.search.opts.whole_word;
                if widgets::checkbox(ui, &mut ww, "Whole words").changed() {
                    d.search.opts.whole_word = ww;
                    run = true;
                }
                let mut st = d.search.opts.strict_letters;
                if widgets::checkbox(ui, &mut st, "Exact letters").on_hover_text("Off: Arabic and Kurdish letter variants, vowel marks and digits match each other.").changed() {
                    d.search.opts.strict_letters = st;
                    run = true;
                }
            });
        }
        if run {
            self.run_search(i);
        }
        let d = &mut self.docs[i];
        ui.add_space(4.0);
        if d.search.running {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new("Searching…").color(p.muted));
            });
        } else if !d.search.searched.is_empty() {
            ui.horizontal(|ui| {
                let n = d.search.hits.len();
                ui.label(RichText::new(match n {
                    0 => "No matches".to_string(),
                    1 => "1 match".to_string(),
                    n => format!("{} of {n} matches", d.search.current + 1),
                }).color(p.muted).size(12.5));
                if n > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Icon::DOWN, "Next match (Enter)").clicked() {
                            d.search.current = (d.search.current + 1) % n;
                            let (pg, _, _) = d.search.hits[d.search.current];
                            d.go_to(pg);
                        }
                        if widgets::icon_button(ui, Icon::UP, "Previous match").clicked() {
                            d.search.current = (d.search.current + n - 1) % n;
                            let (pg, _, _) = d.search.hits[d.search.current];
                            d.go_to(pg);
                        }
                    });
                }
            });
        }
        ui.add_space(4.0);
        let hits = d.search.hits.clone();
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("hits").auto_shrink([false, false]).show_rows(ui, 46.0, hits.len(), |ui, range| {
            for k in range {
                let (pg, a, b) = hits[k];
                let snippet = d
                    .page_data(pg)
                    .map(|data| {
                        let s = a.saturating_sub(24);
                        let e = (b + 30).min(data.chars.len().saturating_sub(1));
                        search::text_of(&data.chars, s, e).replace(['\r', '\n'], " ")
                    })
                    .unwrap_or_default();
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                if k == d.search.current {
                    ui.painter().rect_filled(row, 6, p.selected);
                } else if resp.hovered() {
                    ui.painter().rect_filled(row, 6, p.hover);
                }
                ui.painter().text(row.left_top() + vec2(8.0, 4.0), Align2::LEFT_TOP, format!("Page {}", pg + 1), semibold(12.0), p.muted);
                let tr = Rect::from_min_max(row.left_top() + vec2(8.0, 20.0), row.right_bottom() - vec2(6.0, 2.0));
                widgets::text_in(ui, tr, &snippet, regular(12.5), p.text);
                if resp.clicked() {
                    pick = Some(k);
                }
            }
        });
        if let Some(k) = pick {
            d.search.current = k;
            let (pg, a, _) = hits[k];
            let y = d.page_data(pg).and_then(|data| data.chars.get(a).map(|c| d.geom(pg).rect_to_display(&c.loose)[1])).unwrap_or(0.0);
            d.page = pg;
            d.pending_scroll = Some((pg, (y - 60.0).max(0.0)));
        }
    }

    /// Searches every page on the engine thread.
    pub fn run_search(&mut self, i: usize) {
        let d = &mut self.docs[i];
        let q = d.search.query.trim().to_string();
        d.search.hits.clear();
        d.search.current = 0;
        d.search.searched = q.clone();
        if q.is_empty() {
            return;
        }
        d.search.running = true;
        d.search.gen += 1;
        let gen = d.search.gen;
        let opts = d.search.opts;
        let id = d.id;
        let n = d.page_count();
        // One job per page keeps the pages drawing meanwhile.
        for pg in 0..n {
            let q = q.clone();
            self.job(
                move |s| {
                    let data = s.page_data(id, pg).ok();
                    let v = s.get(id).ok().and_then(|d| d.page_versions.get(pg).copied()).unwrap_or(0);
                    data.map(|data| {
                        let prep = search::prepare(&data.chars, &opts);
                        let hits = search::find(&prep, &q, &opts);
                        (hits, Arc::new(data), v)
                    })
                },
                move |app, r| {
                    let Some(d) = app.docs.iter_mut().find(|d| d.id == id) else { return };
                    if d.search.gen != gen {
                        return;
                    }
                    if let Some((hits, data, v)) = r {
                        // Keep the text only of pages with hits (needed to
                        // draw them): keeping every page of a large file
                        // costs hundreds of megabytes. Other pages load
                        // their text again when shown.
                        if !hits.is_empty() || d.data.contains_key(&pg) {
                            d.data.insert(pg, (v, data));
                        }
                        for (a, b) in hits {
                            d.search.hits.push((pg, a, b));
                        }
                    }
                    if pg + 1 == n {
                        d.search.running = false;
                        d.search.hits.sort();
                        if let Some(&(p0, _, _)) = d.search.hits.first() {
                            if !d.search.hits.iter().any(|h| h.0 == d.page) {
                                d.go_to(p0);
                            }
                        }
                    }
                },
            );
        }
    }

    fn side_comments(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let i = self.active;
        let id = self.docs[i].id;
        let n = self.docs[i].page_count();
        // Comments come with page data; ask for the pages we lack.
        let missing: Vec<usize> = (0..n).filter(|&k| self.docs[i].page_data(k).is_none() && !self.docs[i].data_asked.contains(&(k, self.docs[i].version(k)))).take(30).collect();
        for k in missing {
            let v = self.docs[i].version(k);
            self.docs[i].data_asked.insert((k, v));
            self.fetch_page_data(id, k);
        }
        let d = &mut self.docs[i];
        let mut list = Vec::new();
        for k in 0..n {
            if let Some(data) = d.page_data(k) {
                for a in &data.annots {
                    if !matches!(a.kind, "Link" | "Widget" | "Popup") {
                        list.push((k, a.clone()));
                    }
                }
            }
        }
        if list.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(Icon::COMMENT.glyph()).size(26.0).color(p.faint));
                ui.label(RichText::new("No comments yet").color(p.muted));
                ui.add(egui::Label::new(RichText::new("Use Comment to highlight, draw and add notes.").size(12.0).color(p.faint)).wrap());
            });
            return;
        }
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("comments").auto_shrink([false, false]).show(ui, |ui| {
            for (k, a) in &list {
                let selected = d.annot_sel == Some((*k, a.index));
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if a.contents.is_empty() { 40.0 } else { 58.0 }), Sense::click());
                if selected {
                    ui.painter().rect_filled(row, 6, p.selected);
                } else if resp.hovered() {
                    ui.painter().rect_filled(row, 6, p.hover);
                }
                let c = a.color.map(|c| Color32::from_rgb(c[0], c[1], c[2])).unwrap_or(p.accent);
                ui.painter().circle_filled(row.left_top() + vec2(12.0, 14.0), 5.0, c);
                ui.painter().text(row.left_top() + vec2(24.0, 5.0), Align2::LEFT_TOP, a.kind, semibold(12.5), p.text);
                ui.painter().text(row.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, format!("p. {}", k + 1), regular(11.5), p.faint);
                if !a.author.is_empty() {
                    widgets::text_in(ui, Rect::from_min_max(row.left_top() + vec2(24.0, 20.0), pos2(row.right() - 8.0, row.top() + 36.0)), &a.author, regular(11.5), p.muted);
                }
                if !a.contents.is_empty() {
                    widgets::text_in(ui, Rect::from_min_max(row.left_top() + vec2(24.0, 36.0), pos2(row.right() - 8.0, row.top() + 54.0)), &a.contents, regular(12.5), p.text);
                }
                if resp.clicked() {
                    pick = Some((*k, a.index, a.rect));
                }
            }
        });
        if let Some((k, idx, r)) = pick {
            d.annot_sel = Some((k, idx));
            d.set_tool(Tool::Select);
            d.annot_sel = Some((k, idx));
            let g = d.geom(k);
            let y = g.rect_to_display(&r)[1];
            d.page = k;
            d.pending_scroll = Some((k, (y - 80.0).max(0.0)));
        }
    }

    fn side_signatures(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let i = self.active;
        let Some(checks) = self.docs[i].checks.clone() else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new("Checking signatures…").color(p.muted));
            });
            return;
        };
        egui::ScrollArea::vertical().id_salt("sigs").auto_shrink([false, false]).show(ui, |ui| {
            for (k, c) in checks.iter().enumerate() {
                let (color, title) = if !c.intact {
                    (p.danger, "Signature is not valid")
                } else if !c.trusted {
                    (p.warn, "Signed, signer not verified")
                } else {
                    (p.ok, "Valid signature")
                };
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if c.intact { Icon::CERT.glyph() } else { Icon::ERROR.glyph() }).color(color).size(18.0));
                        ui.label(RichText::new(title).font(semibold(14.0)).color(color));
                    });
                    let name = if c.signer.is_empty() { "Unknown signer".to_string() } else { c.signer.clone() };
                    bidi::label(ui, &format!("Signature {}: {name}", k + 1), 13.0, false, p.text);
                    if !c.issuer.is_empty() {
                        ui.label(RichText::new(format!("Issued by {}", c.issuer)).size(12.0).color(p.muted));
                    }
                    if !c.time.is_empty() {
                        ui.label(RichText::new(format!("Time: {}", pretty_pdf_date(&c.time))).size(12.0).color(p.muted));
                    }
                    if !c.reason.is_empty() {
                        bidi::label(ui, &format!("Reason: {}", c.reason), 12.0, false, p.muted);
                    }
                    let mut notes = Vec::new();
                    if c.intact {
                        notes.push(if c.covers_whole_file { "The document has not been changed since it was signed." } else { "Changes were added after this signature (for example another signature or form data)." });
                    }
                    if !c.trusted && c.intact {
                        notes.push("The certificate does not chain to a root Windows trusts, so who signed cannot be confirmed.");
                    }
                    if !c.problem.is_empty() {
                        notes.push(&c.problem);
                    }
                    for n in notes {
                        ui.add(egui::Label::new(RichText::new(n).size(12.0).color(p.text)).wrap());
                    }
                    ui.label(RichText::new(format!("Type: {}", c.sub_filter)).size(11.5).color(p.faint));
                });
                ui.add_space(6.0);
            }
        });
    }

    pub fn check_signatures(&mut self) {
        let i = self.active;
        let id = self.docs[i].id;
        self.docs[i].side = SideTab::Signatures;
        self.docs[i].show_side = true;
        self.job(
            move |s| {
                let d = s.get(id)?;
                let bytes = d.doc.save(false)?;
                // Check against the bytes as saved (an unchanged file keeps its bytes).
                let bytes = match &d.path {
                    Some(p) if !d.dirty => std::fs::read(p).unwrap_or(bytes),
                    _ => bytes,
                };
                let doc = crate::pdfium::Document::open(bytes.clone(), &d.password).map_err(|e| e.to_string())?;
                Ok::<_, String>(crate::pdf::digsig::verify(&doc, &bytes))
            },
            move |app, r| {
                let Some(d) = app.docs.iter_mut().find(|d| d.id == id) else { return };
                match r {
                    Ok(c) => d.checks = Some(c),
                    Err(e) => {
                        d.checks = Some(Vec::new());
                        app.toast(e, true);
                    }
                }
            },
        );
    }

    // ----------------------------------------------------------------------------------
    // Actions from the canvas
    // ----------------------------------------------------------------------------------

    pub fn fetch_page_data(&self, id: crate::engine::DocId, page: usize) {
        self.job(
            move |s| {
                let v = s.get(id).ok().and_then(|d| d.page_versions.get(page).copied()).unwrap_or(0);
                s.page_data(id, page).ok().map(|d| (v, d))
            },
            move |app, r| {
                if let (Some(d), Some((v, data))) = (app.docs.iter_mut().find(|d| d.id == id), r) {
                    d.data.insert(page, (v, Arc::new(data)));
                    // Scrolling through a long file must not keep the text of
                    // every page: drop pages far away (they load again when
                    // shown), except those with search hits.
                    if d.data.len() > 96 {
                        let hits: std::collections::HashSet<usize> = d.search.hits.iter().map(|h| h.0).collect();
                        let mut dropped = Vec::new();
                        for (p, (_, data)) in d.data.iter_mut() {
                            if p.abs_diff(page) > 32 && !hits.contains(p) && !data.light {
                                // Keep comments, links and fields (the comments
                                // list needs them); drop the characters.
                                let mut light = (**data).clone();
                                light.chars = Vec::new();
                                light.light = true;
                                *data = Arc::new(light);
                                dropped.push(*p);
                            }
                        }
                        d.data_asked.retain(|(p, _)| !dropped.contains(p));
                    }
                }
            },
        );
    }

    fn author(&self) -> String {
        self.settings.author.clone()
    }

    fn do_action(&mut self, a: Action) {
        let i = self.active;
        let id = self.docs[i].id;
        let author = self.author();
        let c = self.tool_color;
        let rgba = [c[0], c[1], c[2], 255];
        let width = self.tool_width;
        match a {
            Action::NeedData(page) => self.fetch_page_data(id, page),
            Action::Markup { page, tool, boxes } => {
                let kind = match tool {
                    Tool::Underline => annot::Markup::Underline,
                    Tool::Strike => annot::Markup::StrikeOut,
                    _ => annot::Markup::Highlight,
                };
                let h = if tool == Tool::Highlight { self.settings.highlight } else { c };
                let color = [h[0], h[1], h[2], 255];
                self.edit(id, Some(vec![page]), "", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::add_markup(&mut p, kind, &boxes, color, &author, "")
                });
            }
            Action::Note { page, at } => self.dialog = Some(Dialog::Note { page, at, text: String::new() }),
            Action::TextBox { page, at } => self.dialog = Some(Dialog::TextBox { page, at, text: String::new() }),
            Action::AddText { page, at } => self.dialog = Some(Dialog::AddText { page, at, text: String::new() }),
            Action::Ink { page, points } => {
                self.edit(id, Some(vec![page]), "", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::add_ink(&mut p, &[points], rgba, width, &author)
                });
            }
            Action::Shape { page, tool, from, to } => {
                let shape = match tool {
                    Tool::Ellipse => annot::Shape::Ellipse,
                    Tool::Line => annot::Shape::Line,
                    Tool::Arrow => annot::Shape::Arrow,
                    _ => annot::Shape::Rect,
                };
                self.edit(id, Some(vec![page]), "", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::add_shape(&mut p, shape, from, to, rgba, width, None, &author)
                });
            }
            Action::Stamp { page, at } => {
                let (label, color) = annot::STAMPS[self.stamp.min(annot::STAMPS.len() - 1)];
                self.edit(id, Some(vec![page]), "", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::add_stamp(&mut p, at.0, at.1, label, color, 20.0, &author).map(|_| ())
                });
            }
            Action::AddImage { page, area } => {
                let Some(path) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]).pick_file() else { return };
                self.edit(id, Some(vec![page]), "Picture added.", move |doc| {
                    let (jpeg, rgba, w, h) = pdf::organize::load_image(&path)?;
                    // Keep the picture's proportions inside the dragged area.
                    let k = (area.width() / w as f32).min(area.height() / h as f32);
                    let (pw, ph) = (w as f32 * k, h as f32 * k);
                    let r = PdfRect::new(area.left + (area.width() - pw) / 2.0, area.bottom + (area.height() - ph) / 2.0, 0.0, 0.0);
                    let r = PdfRect::new(r.left, r.bottom, r.left + pw, r.bottom + ph);
                    match rgba {
                        Some(img) => stamp::place_image(doc, page, &img, r),
                        None => stamp::place_jpeg(doc, page, &jpeg, r),
                    }
                });
            }
            Action::WhiteOut { page, area } => {
                self.edit(id, Some(vec![page]), "Covered. (Use Redact to remove content for good.)", move |doc| stamp::cover(doc, page, area, [255, 255, 255]));
            }
            Action::Crop { page, area } => self.dialog = Some(Dialog::Crop { page, area, all: false }),
            Action::Signature { page, area, click } => {
                if self.settings.signatures.is_empty() {
                    self.dialog = Some(Dialog::new_signature());
                    return;
                }
                let sig = self.settings.signatures[self.sig_choice.min(self.settings.signatures.len() - 1)].clone();
                self.place_signature(id, page, area, click, sig);
            }
            Action::MoveAnnot { page, index, dx, dy } => {
                self.edit(id, Some(vec![page]), "", move |doc| {
                    let mut p = doc.page(page)?;
                    annot::move_by(&mut p, index, dx, dy)
                });
                self.docs[i].annot_sel = Some((page, index));
            }
            Action::EditAnnot { page, index } => {
                let text = self.docs[i].page_data(page).and_then(|d| d.annots.iter().find(|a| a.index == index).map(|a| a.contents.clone())).unwrap_or_default();
                self.dialog = Some(Dialog::EditAnnot { page, index, text });
            }
            Action::Link(target) => match target {
                LinkTarget::Page(pg, y) => {
                    let d = &mut self.docs[i];
                    if pg < d.page_count() {
                        let g = d.geom(pg);
                        let dy = y.map(|y| g.to_display(g.bbox.left, y).1).unwrap_or(0.0).max(0.0);
                        d.page = pg;
                        d.pending_scroll = Some((pg, dy));
                    }
                }
                LinkTarget::Uri(u) => {
                    if openable_link(&u) {
                        self.dialog = Some(Dialog::OpenLink(u));
                    } else {
                        self.toast(format!("Links of this kind are not opened: {u}"), true);
                    }
                }
            },
            Action::FieldClick { page, field } => match field.kind {
                FieldKind::Text => {
                    self.docs[i].field_edit = Some(doc::FieldEdit { page, annot: field.annot, text: field.value.clone(), rect: field.rect, multiline: field.multiline, focus: true });
                }
                FieldKind::CheckBox | FieldKind::Radio => {
                    self.edit(id, Some(vec![page]), "", move |doc| {
                        doc.init_forms();
                        pdf::forms::toggle(doc, page, field.annot)
                    });
                }
                FieldKind::ComboBox | FieldKind::ListBox => {
                    self.dialog = Some(Dialog::Choice { page, annot: field.annot, name: if field.tooltip.is_empty() { field.name.clone() } else { field.tooltip.clone() }, options: field.options.clone(), selected: field.selected.first().copied() });
                }
                FieldKind::Signature => {
                    self.open_dialog("digsign");
                }
                _ => {}
            },
        }
    }

    /// The text box over a form field being filled.
    fn field_editor(&mut self, ui: &mut Ui) {
        let i = self.active;
        let Some((fpage, frect)) = self.docs[i].field_edit.as_ref().map(|f| (f.page, f.rect)) else { return };
        let d_rect = {
            let d = &self.docs[i];
            let origin = d.viewport.min - d.viewport_offset;
            d.page_rect_to_screen(fpage, &frect, origin)
        };
        let fe = self.docs[i].field_edit.as_mut().unwrap();
        let p = pal(ui);
        let mut commit = false;
        let mut cancel = false;
        egui::Area::new(egui::Id::new("field-edit")).fixed_pos(d_rect.min).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            Frame::new().fill(p.card).stroke(Stroke::new(1.5_f32, p.accent)).inner_margin(Margin::same(2)).show(ui, |ui| {
                let w = d_rect.width().max(120.0);
                let edit = if fe.multiline {
                    egui::TextEdit::multiline(&mut fe.text).desired_width(w - 4.0).desired_rows(((d_rect.height() / 18.0) as usize).max(2))
                } else {
                    egui::TextEdit::singleline(&mut fe.text).desired_width(w - 4.0)
                };
                let r = ui.add(edit);
                if fe.focus {
                    r.request_focus();
                    fe.focus = false;
                }
                let enter = ui.input(|inp| inp.key_pressed(egui::Key::Enter) && (!fe.multiline || inp.modifiers.command));
                if (r.lost_focus() && !ui.input(|inp| inp.key_pressed(egui::Key::Escape))) || enter {
                    commit = true;
                }
                if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.docs[i].field_edit = None;
        } else if commit {
            let fe = self.docs[i].field_edit.take().unwrap();
            let id = self.docs[i].id;
            let old = self.docs[i].page_data(fe.page).and_then(|d| d.fields.iter().find(|f| f.annot == fe.annot).map(|f| f.value.clone()));
            if old.as_deref() != Some(fe.text.as_str()) {
                let (page, annot, text) = (fe.page, fe.annot, fe.text.clone());
                self.edit(id, Some(vec![page]), "", move |doc| pdf::forms::set_text(doc, page, annot, &text));
            }
        }
    }

    pub fn place_signature(&mut self, id: crate::engine::DocId, page: usize, area: PdfRect, click: bool, sig: crate::settings::SavedSignature) {
        // A click places a signature 180 points wide.
        let aspect = if !sig.strokes.is_empty() { sig.aspect.max(0.2) } else { 3.2 };
        let area = if click || area.width() < 8.0 {
            let w = 180.0;
            let h = w / aspect;
            PdfRect::new(area.left - w / 2.0, area.bottom - h / 2.0, area.left + w / 2.0, area.bottom + h / 2.0)
        } else {
            area
        };
        let color = [sig.color[0], sig.color[1], sig.color[2], 255];
        self.edit(id, Some(vec![page]), "Signature added.", move |doc| {
            if let Some(path) = &sig.image {
                let (_, rgba, w, h) = pdf::organize::load_image(path)?;
                let img = match rgba {
                    Some(i) => i,
                    None => {
                        let im = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
                        crate::pdfium::Rgba { width: w, height: h, pixels: im.into_raw() }
                    }
                };
                let k = (area.width() / w as f32).min(area.height() / h as f32);
                let r = PdfRect::new(area.left, area.bottom, area.left + w as f32 * k, area.bottom + h as f32 * k);
                return stamp::place_image(doc, page, &img, r);
            }
            if !sig.strokes.is_empty() {
                // Strokes are in a 0..1 box (y down) of the saved aspect.
                let g = doc.page(page)?.geom();
                let d = g.rect_to_display(&area);
                let (bw, bh) = (d[2] - d[0], d[3] - d[1]);
                let k = (bw / aspect).min(bh);
                let (w, h) = (k * aspect, k);
                let (u0, v0) = (d[0] + (bw - w) / 2.0, d[1] + (bh - h) / 2.0);
                let strokes: Vec<Vec<(f32, f32)>> = sig.strokes.iter().map(|s| s.iter().map(|&(x, y)| g.to_page(u0 + x * w, v0 + y * h)).collect()).collect();
                return stamp::place_strokes(doc, page, &strokes, color, (h * 0.035).clamp(0.8, 3.0));
            }
            let style = if sig.text_style == 1 { pdf::textdraw::Style::Script2 } else { pdf::textdraw::Style::Script };
            let size = (area.height() * 0.6).clamp(10.0, 60.0);
            let st = pdf::TextStyle { size, color, style, align: pdf::textdraw::Align::Auto, angle: 0.0 };
            let (tw, th) = pdf::measure(&sig.text, &st);
            let k = (area.width() / tw.max(1.0)).min(1.0);
            let st = pdf::TextStyle { size: size * k, ..st };
            stamp::place_text(doc, page, &sig.text, area.left, area.bottom + (area.height() + th * k) / 2.0, &st).map(|_| ())
        });
    }

    // ----------------------------------------------------------------------------------
    // Pages (organise)
    // ----------------------------------------------------------------------------------

    fn organise_bar(&mut self, ui: &mut Ui) {
        let i = self.active;
        let sel: Vec<usize> = self.docs[i].org_sel.iter().copied().collect();
        let has = !sel.is_empty();
        let n = self.docs[i].page_count();
        let p = pal(ui);
        ui.label(RichText::new(if has { format!("{} of {n} selected", sel.len()) } else { format!("{n} pages") }).color(p.muted).size(12.5));
        ui.add_space(6.0);
        let id = self.docs[i].id;
        let pages = if has { sel.clone() } else { (0..n).collect() };
        if small_button(ui, Icon::ROTATE_LEFT, "Left").on_hover_text("Turn left (selected, or all pages)").clicked() {
            let pg = pages.clone();
            self.edit(id, Some(pages.clone()), "", move |d| pdf::organize::rotate(d, &pg, -1));
        }
        if small_button(ui, Icon::ROTATE, "Right").on_hover_text("Turn right (selected, or all pages)").clicked() {
            let pg = pages.clone();
            self.edit(id, Some(pages.clone()), "", move |d| pdf::organize::rotate(d, &pg, 1));
        }
        if ui.add_enabled(has, egui::Button::new(Icon::DELETE.with("Delete")).min_size(vec2(0.0, 28.0))).clicked() {
            self.delete_pages(sel.clone());
        }
        if ui.add_enabled(has, egui::Button::new(Icon::COPY.with("Duplicate")).min_size(vec2(0.0, 28.0))).clicked() {
            let s2 = sel.clone();
            self.edit(id, None, "Pages duplicated.", move |d| pdf::organize::duplicate(d, &s2));
        }
        if ui.add_enabled(has, egui::Button::new(Icon::EXPORT.with("Extract")).min_size(vec2(0.0, 28.0))).on_hover_text("Save the selected pages as a new PDF").clicked() {
            self.extract_pages(sel.clone());
        }
        if small_button(ui, Icon::BLANK, "Blank page").clicked() {
            let at = sel.last().map(|x| x + 1).unwrap_or(n);
            self.edit(id, None, "Blank page added.", move |d| pdf::organize::insert_blank(d, at, 1, Some(at.saturating_sub(1))));
        }
        if small_button(ui, Icon::ADD, "Insert file…").clicked() {
            if let Some(files) = rfd::FileDialog::new().add_filter("PDFs and pictures", &["pdf", "png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]).pick_files() {
                self.organise_insert_files(files);
            }
        }
        if small_button(ui, Icon::GRID, "Split…").clicked() {
            self.open_dialog("split");
        }
        ui.add(egui::Slider::new(&mut self.docs[i].org_size, 90.0..=260.0).show_value(false)).on_hover_text("Thumbnail size");
    }

    pub fn delete_pages(&mut self, pages: Vec<usize>) {
        let i = self.active;
        let n = self.docs[i].page_count();
        if pages.len() >= n {
            self.toast("A PDF needs at least one page: keep one or more pages.", true);
            return;
        }
        let id = self.docs[i].id;
        self.docs[i].org_sel.clear();
        let k = pages.len();
        self.edit(id, None, if k == 1 { "Page deleted." } else { "Pages deleted." }, move |d| pdf::organize::delete(d, &pages));
    }

    fn extract_pages(&mut self, pages: Vec<usize>) {
        let i = self.active;
        let id = self.docs[i].id;
        let base = std::path::Path::new(&self.docs[i].sum.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name = format!("{base} (pages {}).pdf", pdf::ranges::format(&pages).replace(", ", ","));
        if self.demo {
            self.job(move |s| pdf::organize::extract(&s.get(id)?.doc, &pages), move |app, r| match r {
                Ok(b) => app.open_bytes(b, name),
                Err(e) => app.toast(e, true),
            });
            return;
        }
        let Some(path) = self.ask_save_path(&name, "pdf") else { return };
        self.job(
            move |s| {
                let b = pdf::organize::extract(&s.get(id)?.doc, &pages)?;
                App::write_file(&path, &b).map(|_| path)
            },
            |app, r| match r {
                Ok(p) => app.toast(format!("Saved {}", p.display()), false),
                Err(e) => app.toast(e, true),
            },
        );
    }

    pub fn organise_insert_files(&mut self, files: Vec<std::path::PathBuf>) {
        let i = self.active;
        let id = self.docs[i].id;
        let at = self.docs[i].org_sel.iter().last().map(|x| x + 1).unwrap_or(self.docs[i].page_count());
        self.edit(id, None, "Pages inserted.", move |doc| {
            let mut pos = at;
            for f in &files {
                let bytes = if App::is_image(f) {
                    pdf::organize::images_to_pdf(std::slice::from_ref(f), pdf::organize::ImagePage::FitImage, 0.0)?
                } else {
                    std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?
                };
                let other = crate::pdfium::Document::open(bytes, "").map_err(|e| format!("{}: {e}", f.display()))?;
                let n = other.page_count();
                pdf::organize::insert_from(doc, &other, &(0..n).collect::<Vec<_>>(), pos)?;
                pos += n;
            }
            Ok(())
        });
    }

    fn organiser(&mut self, ui: &mut Ui, wanted: &mut Vec<TileKey>) {
        let p = pal(ui);
        let night = self.settings.night;
        let mut moved: Option<(Vec<usize>, usize)> = None;
        let mut open_page = None;
        {
            let App { docs, textures, frame_no, active, .. } = self;
            let d = &mut docs[*active];
            let n = d.page_count();
            let cell_w = d.org_size + 28.0;
            let cols = ((ui.available_width() - 24.0) / cell_w).floor().max(1.0) as usize;
            let cell_h = d.org_size * 1.414 + 44.0;
            let rows = n.div_ceil(cols);
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let mut drop_at: Option<usize> = None;
            egui::ScrollArea::vertical().id_salt(("organise", d.id)).auto_shrink([false, false]).show_rows(ui, cell_h, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        for col in 0..cols {
                            let k = row * cols + col;
                            if k >= n {
                                break;
                            }
                            let (cell, resp) = ui.allocate_exact_size(vec2(cell_w, cell_h), Sense::click_and_drag());
                            let g = d.sum.pages[k];
                            let (tw, th) = {
                                let s = d.org_size / g.width.max(g.height).max(1.0) * g.width.max(g.height);
                                let k2 = s / g.width.max(g.height);
                                (g.width * k2, g.height * k2)
                            };
                            let max_h = d.org_size * 1.414;
                            let (tw, th) = if th > max_h { (tw * max_h / th, max_h) } else { (tw, th) };
                            let rect = Rect::from_min_size(pos2(cell.center().x - tw / 2.0, cell.top() + 8.0 + (max_h - th) / 2.0), vec2(tw, th));
                            let selected = d.org_sel.contains(&k);
                            if selected {
                                ui.painter().rect_filled(cell.shrink(3.0), 10, p.selected);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(cell.shrink(3.0), 10, p.hover);
                            }
                            doc::paint_thumb(ui, textures, *frame_no, d.id, k, d.version(k), &g, rect, night, wanted);
                            if selected {
                                ui.painter().rect_stroke(rect.expand(2.0), 3, Stroke::new(2.0_f32, p.accent), StrokeKind::Outside);
                            }
                            let label = format!("{}", k + 1);
                            ui.painter().text(pos2(cell.center().x, cell.bottom() - 16.0), Align2::CENTER_CENTER, label, if selected { semibold(13.0) } else { regular(13.0) }, if selected { p.accent } else { p.muted });
                            if g.rotation != 0 {
                                ui.painter().text(rect.right_top() + vec2(-4.0, 4.0), Align2::RIGHT_TOP, Icon::ROTATE.glyph(), regular(12.0), p.accent);
                            }
                            if resp.clicked() {
                                let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                                if shift {
                                    let a = d.org_anchor.unwrap_or(k);
                                    d.org_sel = (a.min(k)..=a.max(k)).collect();
                                } else if ctrl {
                                    if !d.org_sel.remove(&k) {
                                        d.org_sel.insert(k);
                                    }
                                    d.org_anchor = Some(k);
                                } else {
                                    d.org_sel.clear();
                                    d.org_sel.insert(k);
                                    d.org_anchor = Some(k);
                                }
                            }
                            if resp.double_clicked() {
                                open_page = Some(k);
                            }
                            if resp.drag_started() {
                                if !d.org_sel.contains(&k) {
                                    d.org_sel.clear();
                                    d.org_sel.insert(k);
                                }
                                d.org_drag = Some(k);
                            }
                            // Where a dragged page would go.
                            if d.org_drag.is_some() {
                                if let Some(pp) = pointer {
                                    if cell.contains(pp) {
                                        let before = pp.x < cell.center().x;
                                        let at = if before { k } else { k + 1 };
                                        drop_at = Some(at);
                                        let x = if before { cell.left() } else { cell.right() };
                                        ui.painter().vline(x, cell.y_range().shrink(6.0), Stroke::new(3.0_f32, p.accent));
                                    }
                                }
                            }
                        }
                    });
                }
            });
            if d.org_drag.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pp) = pointer {
                    let count = d.org_sel.len();
                    ui.painter().text(pp + vec2(14.0, 10.0), Align2::LEFT_TOP, if count == 1 { "1 page".to_string() } else { format!("{count} pages") }, semibold(13.0), p.accent);
                }
                if ui.input(|i| i.pointer.any_released()) {
                    if let Some(at) = drop_at {
                        let sel: Vec<usize> = d.org_sel.iter().copied().collect();
                        moved = Some((sel, at));
                    }
                    d.org_drag = None;
                }
            }
        }
        if let Some(k) = open_page {
            let d = &mut self.docs[self.active];
            d.set_tool(Tool::Select);
            d.go_to(k);
        }
        if let Some((sel, at)) = moved {
            let i = self.active;
            let n = self.docs[i].page_count();
            // The new order: the moved pages inserted at `at`.
            let rest: Vec<usize> = (0..n).filter(|k| !sel.contains(k)).collect();
            let before = rest.iter().filter(|&&k| k < at).count();
            let mut order = rest.clone();
            for (j, s) in sel.iter().enumerate() {
                order.insert(before + j, *s);
            }
            if order != (0..n).collect::<Vec<_>>() {
                let id = self.docs[i].id;
                self.docs[i].org_sel = (before..before + sel.len()).collect();
                self.edit(id, None, "", move |d| pdf::organize::reorder(d, &order));
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // Presentation and printing
    // ----------------------------------------------------------------------------------

    pub fn start_presenting(&mut self) {
        if self.docs.is_empty() {
            return;
        }
        self.presenting = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }

    pub fn presentation(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let (next, prev) = ctx.input(|inp| {
            (
                inp.key_pressed(egui::Key::ArrowRight) || inp.key_pressed(egui::Key::ArrowDown) || inp.key_pressed(egui::Key::PageDown) || inp.key_pressed(egui::Key::Space) || inp.pointer.primary_clicked() || inp.raw_scroll_delta.y < -1.0,
                inp.key_pressed(egui::Key::ArrowLeft) || inp.key_pressed(egui::Key::ArrowUp) || inp.key_pressed(egui::Key::PageUp) || inp.key_pressed(egui::Key::Backspace) || inp.pointer.secondary_clicked() || inp.raw_scroll_delta.y > 1.0,
            )
        });
        let n = self.docs[i].page_count();
        if next && self.docs[i].page + 1 < n {
            self.docs[i].page += 1;
        }
        if prev && self.docs[i].page > 0 {
            self.docs[i].page -= 1;
        }
        let mut wanted = Vec::new();
        let mut previews = Vec::new();
        let night = self.settings.night;
        egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
            let App { docs, textures, frame_no, .. } = self;
            let d = &docs[i];
            let pg = d.page;
            let g = d.sum.pages[pg];
            let avail = ui.max_rect();
            let z = (avail.width() / g.width).min(avail.height() / g.height);
            let rect = Rect::from_center_size(avail.center(), vec2(g.width * z, g.height * z));
            doc::paint_page(ui, textures, *frame_no, d.id, pg, d.version(pg), &g, rect, avail, night, true, &mut wanted, &mut previews);
            ui.painter().text(avail.right_bottom() - vec2(16.0, 12.0), Align2::RIGHT_BOTTOM, format!("{} / {n}", pg + 1), regular(13.0), Color32::from_gray(120));
            // Draw the next page ahead of time.
            if pg + 1 < n {
                let g2 = d.sum.pages[pg + 1];
                let z2 = (avail.width() / g2.width).min(avail.height() / g2.height);
                let q = doc::quantize(z2 * ui.ctx().pixels_per_point());
                let _ = q;
            }
        });
        let mut all = previews;
        all.extend(wanted);
        self.engine.want(all);
    }

    pub fn print_current(&mut self) {
        let Some(d) = self.current() else { return };
        if self.demo {
            self.toast("Demo: printing is switched off.", false);
            return;
        }
        let (id, n, page, title) = (d.id, d.page_count(), d.page, d.sum.name.clone());
        let job = match pdf::print::choose(self.hwnd, n, page) {
            Ok(Some(j)) => j,
            Ok(None) => return,
            Err(e) => {
                self.toast(e, true);
                return;
            }
        };
        let total = job.pages.len() * job.copies as usize;
        self.busy = Some(Busy { title: "Printing…".into(), done: 0, total });
        let progress = self.progress_sender();
        let job = SendJob(job);
        self.job(
            move |s| {
                let job = job;
                let doc = &s.get(id)?.doc;
                pdf::print::print(doc, &job.0, &title, pdf::print::Fit::ShrinkOnly, false, |done, total| {
                    progress("Printing…".into(), done, total);
                    true
                })
            },
            |app, r| {
                app.busy = None;
                match r {
                    Ok(()) => app.toast("Sent to the printer.", false),
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }
}

/// The printer job crosses to the engine thread, which alone uses it.
struct SendJob(pdf::print::Job);
// SAFETY: the printer DC is used only by the engine thread after this point.
unsafe impl Send for SendJob {}

/// "D:20261205123000Z" to "2026-12-05 12:30 UTC".
pub fn pretty_pdf_date(s: &str) -> String {
    let t = s.trim_start_matches("D:");
    if t.len() >= 12 && t[..12].chars().all(|c| c.is_ascii_digit()) {
        let tz = if t.contains('Z') { " UTC" } else { "" };
        format!("{}-{}-{} {}:{}{tz}", &t[0..4], &t[4..6], &t[6..8], &t[8..10], &t[10..12])
    } else {
        s.to_string()
    }
}
