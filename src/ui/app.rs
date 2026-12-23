//! Application state, background work and the window frame (header,
//! navigation rail, about dialog, toasts, drag and drop, screenshots).

use super::dialogs::Dialog;
use super::doc::{DocView, Tool};
use super::pages::{BatchState, CompareState, MergeState};
use super::theme::{self, pal_ctx, regular, semibold, Icon};
use super::{widgets, Options};
use crate::context_menu::{self, MenuStatus};
use crate::engine::{DocId, Engine, Store, Summary, TileKey};
use crate::handoff::{self, Intent};
use crate::pdfium::{Document, OpenError};
use crate::settings::{self, Settings, ThemeChoice};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText, Sense, Stroke, TextureHandle,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Viewer,
    Merge,
    Batch,
    Compare,
    Settings,
}

/// Results of background work, delivered to the window thread.
pub enum Msg {
    Call(Box<dyn FnOnce(&mut App) + Send>),
    Tile(TileKey, Option<egui::ColorImage>),
}

struct Toast {
    text: String,
    error: bool,
    born: Instant,
}

struct Shot {
    path: PathBuf,
    frames: u32,
    settled: u32,
    requested: bool,
}

pub struct Tex {
    pub handle: TextureHandle,
    pub used: u64,
}

/// A long task with a progress bar.
pub struct Busy {
    pub title: String,
    pub done: usize,
    pub total: usize,
    /// Set by the Stop button; only for tasks that look at it.
    pub stop: Option<Arc<AtomicBool>>,
}

/// Something to do once a document finished opening.
#[derive(Clone, Debug)]
pub enum AfterOpen {
    Dialog(&'static str),
    Tool(Tool),
}

pub struct App {
    pub demo: bool,
    pub settings: Settings,
    saved_settings: Settings,
    pub tab: Tab,
    pub engine: Engine,
    pub tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub ctx: egui::Context,
    pub docs: Vec<DocView>,
    pub active: usize,
    pub textures: HashMap<TileKey, Tex>,
    pub frame_no: u64,
    toasts: Vec<Toast>,
    pub logo: Option<TextureHandle>,
    shot: Option<Shot>,
    pub about_open: bool,
    last_poll: Instant,
    pub busy: Option<Busy>,
    pub dialog: Option<Dialog>,
    pub merge: MergeState,
    pub batch: BatchState,
    pub compare: CompareState,
    pub menu_status: Option<MenuStatus>,
    pub hwnd: isize,
    /// Full-screen page view.
    pub presenting: bool,
    pub after_open: Option<AfterOpen>,
    /// Closing the window after the user confirmed.
    pub quitting: bool,
    pub opening: usize,
    pub tool_color: [u8; 3],
    pub tool_width: f32,
    pub stamp: usize,
    pub text_size: f32,
    pub text_style: crate::pdf::textdraw::Style,
    pub demo_dir: Option<PathBuf>,
    pub ocr_languages: Option<Vec<(String, String)>>,
    /// The demo view to show once the demo documents are open.
    pub pending_view: Option<String>,
    pub sig_choice: usize,
    /// Protected files waiting for their password dialog.
    passwords: VecDeque<PathBuf>,
    /// A document to show as soon as no dialog is open.
    show_doc: Option<DocId>,
    /// The window was asked to close while a long task was running.
    close_asked: bool,
}

/// Starts the window.
pub fn run(options: Options, icon: egui::IconData) -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title(if options.demo { "PDFKitForge (demo)" } else { "PDFKitForge" })
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([900.0, 600.0])
        .with_drag_and_drop(true)
        .with_icon(icon.clone());
    let native = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("PDFKitForge", native, Box::new(move |cc| Ok(Box::new(App::new(cc, options, icon)))))
}

fn to_color_image(img: crate::pdfium::Rgba) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.pixels)
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, options: Options, icon: egui::IconData) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        let demo = options.demo;
        let live = !demo && options.screenshot.is_none();
        let mut settings = if live { Settings::load(&settings::app_dir()) } else { Settings::default() };
        if !live {
            settings.author = "Demo User".into();
        }
        if options.light {
            settings.theme = ThemeChoice::Light;
        } else if options.screenshot.is_some() {
            settings.theme = ThemeChoice::Dark;
        }
        theme::apply_choice(ctx, settings.theme);
        let logo = (icon.width > 0).then(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
            ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let menu_status = if demo {
            Some(MenuStatus::Off)
        } else {
            std::env::current_exe().ok().map(|exe| context_menu::status(context_menu::CLASSES, &exe))
        };
        let (tx, rx) = channel();
        let tile_tx = tx.clone();
        let tile_ctx = ctx.clone();
        let engine = Engine::start(move |key, r| {
            let _ = tile_tx.send(Msg::Tile(key, r.ok().map(to_color_image)));
            tile_ctx.request_repaint();
        });
        let mut app = App {
            demo,
            saved_settings: settings.clone(),
            tool_color: settings.pen,
            tool_width: settings.pen_width,
            settings,
            tab: Tab::Home,
            engine,
            tx,
            rx,
            ctx: ctx.clone(),
            docs: Vec::new(),
            active: 0,
            textures: HashMap::new(),
            frame_no: 0,
            toasts: Vec::new(),
            logo,
            shot: options.screenshot.clone().map(|path| Shot { path, frames: 0, settled: 0, requested: false }),
            about_open: false,
            last_poll: Instant::now(),
            busy: None,
            dialog: None,
            merge: MergeState::default(),
            batch: BatchState::default(),
            compare: CompareState::default(),
            menu_status,
            hwnd: 0,
            presenting: false,
            after_open: None,
            quitting: false,
            opening: 0,
            stamp: 0,
            text_size: 14.0,
            text_style: crate::pdf::textdraw::Style::Regular,
            demo_dir: None,
            ocr_languages: None,
            pending_view: None,
            sig_choice: 0,
            passwords: VecDeque::new(),
            show_doc: None,
            close_asked: false,
        };
        if demo {
            app.start_demo(options.view.as_deref().unwrap_or("viewer"));
        } else if options.merge {
            app.merge_add(options.files.clone());
            app.tab = Tab::Merge;
        } else {
            for f in options.files.clone() {
                app.open_path(f, String::new());
            }
        }
        app
    }

    // ----------------------------------------------------------------------------------
    // Background work
    // ----------------------------------------------------------------------------------

    /// Runs `work` on the engine thread, then `then` on the window thread.
    pub fn job<R: Send + 'static>(&self, work: impl FnOnce(&mut Store) -> R + Send + 'static, then: impl FnOnce(&mut App, R) + Send + 'static) {
        self.job_or(work, then, App::task_failed);
    }

    /// Like `job`; `failed` runs instead of `then` if `work` crashed, so that
    /// the window never waits for an answer that does not come.
    fn job_or<R: Send + 'static>(&self, work: impl FnOnce(&mut Store) -> R + Send + 'static, then: impl FnOnce(&mut App, R) + Send + 'static, failed: fn(&mut App)) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.engine.run(move |s| {
            let _ = tx.send(answer(std::panic::AssertUnwindSafe(|| work(s)), then, failed));
            ctx.request_repaint();
        });
    }

    /// Runs `work` on a plain background thread (no PDF engine use).
    pub fn spawn<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static, then: impl FnOnce(&mut App, R) + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(answer(std::panic::AssertUnwindSafe(work), then, App::task_failed));
            ctx.request_repaint();
        });
    }

    fn task_failed(&mut self) {
        self.busy = None;
        self.batch.running = false;
        self.compare.running = false;
        self.quitting = false;
        for d in &mut self.docs {
            d.pending = 0;
        }
        self.toast("That did not work: the file has an unexpected structure.", true);
    }

    /// Shows the progress window. With `can_stop` it gets a Stop button that
    /// sets the returned flag.
    pub fn start_busy(&mut self, title: impl Into<String>, total: usize, can_stop: bool) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        self.busy = Some(Busy { title: title.into(), done: 0, total, stop: can_stop.then(|| stop.clone()) });
        stop
    }

    /// Sends a progress update from the engine thread.
    pub fn progress_sender(&self) -> impl Fn(String, usize, usize) + Send + Clone + 'static {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        move |title: String, done: usize, total: usize| {
            let _ = tx.send(Msg::Call(Box::new(move |app: &mut App| {
                if let Some(b) = &mut app.busy {
                    (b.title, b.done, b.total) = (title, done, total);
                }
            })));
            ctx.request_repaint();
        }
    }

    /// Changes a document with an undo step, then refreshes the window.
    /// `pages`: the pages that change (None: the page list may change).
    pub fn edit(&mut self, id: DocId, pages: Option<Vec<usize>>, done: &'static str, f: impl FnOnce(&mut Document) -> Result<(), String> + Send + 'static) {
        // Counts as changed from now on: closing the window right after a
        // click must ask, even if the engine has not got to it yet.
        self.change_starts(id);
        let moved = pages.is_none();
        self.job(
            move |s| {
                let r = s.edit(id, pages.as_deref(), f);
                (r, s.summary(id))
            },
            move |app, (r, sum)| {
                app.change_ends(id, sum);
                match r {
                    Ok(()) => {
                        if !done.is_empty() {
                            app.toast(done, false);
                        }
                        if moved {
                            app.drop_marks(id);
                        }
                    }
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    fn change_starts(&mut self, id: DocId) {
        if let Some(d) = self.docs.iter_mut().find(|d| d.id == id) {
            d.pending += 1;
            d.sum.dirty = true;
        }
    }

    fn change_ends(&mut self, id: DocId, sum: Option<Summary>) {
        if let Some(d) = self.docs.iter_mut().find(|d| d.id == id) {
            d.pending = d.pending.saturating_sub(1);
        }
        if let Some(sum) = sum {
            self.update_summary(sum);
        }
    }

    /// Areas marked for redaction belong to a page number. After pages moved
    /// they would remove the wrong content, so they are dropped.
    fn drop_marks(&mut self, id: DocId) {
        if let Some(d) = self.docs.iter_mut().find(|d| d.id == id) {
            if !d.marks.is_empty() {
                d.marks.clear();
                d.redact_terms.clear();
                self.toast("The redaction marks were cleared because the pages changed. Mark the areas again.", true);
            }
        }
    }

    /// Puts the text being typed into a form field into the document.
    pub fn commit_field(&mut self, idx: usize) {
        let Some(d) = self.docs.get_mut(idx) else { return };
        let Some(fe) = d.field_edit.take() else { return };
        if fe.text == fe.before {
            return;
        }
        let id = d.id;
        self.edit(id, Some(vec![fe.page]), "", move |doc| {
            // The numbers of the boxes on a page change when one is deleted.
            let fields = crate::pdf::forms::fields(doc);
            let on_page = || fields.iter().filter(|f| f.page == fe.page && f.name == fe.name);
            let annot = on_page().find(|f| f.annot == fe.annot).or(on_page().next()).map(|f| f.annot).ok_or("The form field is gone.")?;
            crate::pdf::forms::set_text(doc, fe.page, annot, &fe.text)
        });
    }

    fn commit_all_fields(&mut self) {
        for i in 0..self.docs.len() {
            self.commit_field(i);
        }
    }

    /// A field editor that is no longer on screen must not swallow its text.
    fn commit_hidden_fields(&mut self) {
        for i in 0..self.docs.len() {
            let shown = i == self.active && self.tab == Tab::Viewer && !self.presenting && self.docs[i].tool != Tool::Organise;
            if !shown {
                self.commit_field(i);
            }
        }
    }

    /// Replaces a document with bytes made from its current (unprotected)
    /// bytes, with an undo step.
    pub fn transform(&mut self, id: DocId, title: &str, f: impl FnOnce(Vec<u8>) -> Result<(Vec<u8>, String), String> + Send + 'static) {
        self.transform_pw(id, title, String::new(), f);
    }

    /// Like `transform`, for results that open with a password.
    pub fn transform_pw(&mut self, id: DocId, title: &str, password: String, f: impl FnOnce(Vec<u8>) -> Result<(Vec<u8>, String), String> + Send + 'static) {
        self.start_busy(title, 0, false);
        self.job(
            move |s| {
                let r = (|| {
                    let (locked, signed) = s.get(id).map(|d| (d.doc.is_encrypted(), !d.doc.signatures().is_empty()))?;
                    let bytes = s.plain_bytes(id)?;
                    let (out, mut msg) = crate::pdf::guarded("Working", || f(bytes))?;
                    s.replace(id, out, &password)?;
                    if locked && !s.get(id)?.doc.is_encrypted() && !msg.contains("Password removed") {
                        msg.push_str(" The document is no longer protected: set the password again under Tools > Password and permissions.");
                    }
                    if signed {
                        msg.push_str(" Its digital signatures are no longer valid.");
                    }
                    Ok::<String, String>(msg)
                })();
                (r, s.summary(id))
            },
            move |app, (r, sum)| {
                app.busy = None;
                if let Some(sum) = sum {
                    app.update_summary(sum);
                }
                match r {
                    Ok(msg) => {
                        app.toast(msg, false);
                        app.drop_marks(id);
                    }
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    #[allow(dead_code)]
    pub fn refresh(&self, id: DocId) {
        self.job(move |s| s.summary(id), |app, sum| {
            if let Some(sum) = sum {
                app.update_summary(sum);
            }
        });
    }

    pub fn update_summary(&mut self, sum: Summary) {
        if let Some(d) = self.docs.iter_mut().find(|d| d.id == sum.id) {
            d.set_summary(sum);
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast { text: text.into(), error, born: Instant::now() });
    }

    pub fn demo_toast(&mut self) {
        self.toast("Demo: nothing on this PC is changed.", false);
    }

    fn drain_messages(&mut self) {
        let mut n = 0;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Call(f) => f(self),
                Msg::Tile(key, img) => {
                    self.engine.arrived(&key);
                    if let Some(img) = img {
                        let handle = self.ctx.load_texture(format!("t{:?}", key), img, egui::TextureOptions::LINEAR);
                        self.textures.insert(key, Tex { handle, used: self.frame_no });
                    }
                }
            }
            n += 1;
            if n > 200 {
                self.ctx.request_repaint();
                break;
            }
        }
    }

    /// Drops textures that were not drawn for a while.
    fn evict_textures(&mut self) {
        if self.textures.len() < 160 {
            return;
        }
        let now = self.frame_no;
        let open: Vec<DocId> = self.docs.iter().map(|d| d.id).collect();
        self.textures.retain(|k, t| open.contains(&k.doc) && now.saturating_sub(t.used) < 120);
        if self.textures.len() > 400 {
            let mut v: Vec<(u64, TileKey)> = self.textures.iter().map(|(k, t)| (t.used, *k)).collect();
            v.sort_by_key(|x| x.0);
            for (_, k) in v.iter().take(self.textures.len() - 300) {
                self.textures.remove(k);
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // Opening, saving, closing
    // ----------------------------------------------------------------------------------

    pub fn is_pdf(path: &Path) -> bool {
        path.extension().map(|e| e.eq_ignore_ascii_case("pdf")).unwrap_or(false)
    }

    pub fn is_image(path: &Path) -> bool {
        path.extension()
            .map(|e| ["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"].contains(&e.to_string_lossy().to_lowercase().as_str()))
            .unwrap_or(false)
    }

    /// Opens a PDF from disk (the file is read on the engine thread).
    pub fn open_path(&mut self, path: PathBuf, password: String) {
        if let Some(d) = self.docs.iter().find(|d| d.sum.path.as_deref().map(|p| same_path(p, &path)).unwrap_or(false)) {
            self.show_doc = Some(d.id);
            self.show_waiting();
            return;
        }
        if Self::is_image(&path) {
            // A picture opens as a new one-page PDF.
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() + ".pdf";
            let p2 = path.clone();
            self.opening += 1;
            self.job_or(
                move |s| {
                    let bytes = crate::pdf::organize::images_to_pdf(&[p2], crate::pdf::organize::ImagePage::FitImage, 0.0)?;
                    let id = s.open(bytes, "", None, &name).map_err(|e| e.to_string())?;
                    s.get_mut(id)?.dirty = true;
                    s.summary(id).ok_or_else(|| "The document was closed.".to_string())
                },
                |app, r: Result<Summary, String>| {
                    app.opening -= 1;
                    match r {
                        Ok(sum) => app.add_doc(sum),
                        Err(e) => app.toast(e, true),
                    }
                },
                App::opening_failed,
            );
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.opening += 1;
        let p2 = path.clone();
        let with_password = !password.is_empty();
        self.job_or(
            move |s| {
                let bytes = match std::fs::read(&p2) {
                    Ok(b) => b,
                    Err(e) => return Err(Err(format!("{name}: {e}"))),
                };
                match s.open(bytes, &password, Some(p2.clone()), &name) {
                    Ok(id) => s.summary(id).ok_or(Err("The document was closed.".to_string())),
                    Err(OpenError::Password) => Err(Ok(())),
                    Err(e) => Err(Err(format!("{name}: {e}"))),
                }
            },
            move |app, r: Result<Summary, Result<(), String>>| {
                app.opening -= 1;
                match r {
                    Ok(sum) => {
                        app.settings.opened(&path, sum.pages.len());
                        app.add_doc(sum);
                    }
                    Err(Ok(())) if with_password && app.dialog.is_none() => app.dialog = Some(Dialog::Password { path, pw: String::new(), wrong: true }),
                    Err(Ok(())) => app.passwords.push_back(path),
                    Err(Err(e)) => {
                        app.toast(e, true);
                        app.after_open = None;
                    }
                }
            },
            App::opening_failed,
        );
    }

    fn opening_failed(&mut self) {
        self.opening = self.opening.saturating_sub(1);
        self.after_open = None;
        self.toast("The file could not be opened: it has an unexpected structure.", true);
    }

    /// Opens bytes made in the program (a new, unsaved document).
    pub fn open_bytes(&mut self, bytes: Vec<u8>, name: String) {
        self.opening += 1;
        self.job_or(
            move |s| {
                let id = s.open(bytes, "", None, &name).map_err(|e| e.to_string())?;
                s.get_mut(id)?.dirty = true;
                s.summary(id).ok_or_else(|| "The document was closed.".to_string())
            },
            |app, r: Result<Summary, String>| {
                app.opening -= 1;
                match r {
                    Ok(sum) => app.add_doc(sum),
                    Err(e) => app.toast(e, true),
                }
            },
            App::opening_failed,
        );
    }

    /// Goes to the document that was opened last. Not while a dialog is open:
    /// dialogs work on the document that is shown.
    fn show_waiting(&mut self) {
        if self.modal_open() {
            return;
        }
        let Some(id) = self.show_doc.take() else { return };
        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
            self.active = i;
            self.tab = Tab::Viewer;
        }
    }

    pub fn add_doc(&mut self, sum: Summary) {
        // The same file asked for twice while it was still loading.
        if let Some(p) = &sum.path {
            if let Some(d) = self.docs.iter().find(|d| d.sum.path.as_deref().is_some_and(|q| same_path(p, q))) {
                self.show_doc = Some(d.id);
                let id = sum.id;
                self.engine.run(move |s| s.close(id));
                self.show_waiting();
                return;
            }
        }
        let page = sum.path.as_deref().and_then(|p| self.settings.recent_page(p)).unwrap_or(0).min(sum.pages.len().saturating_sub(1));
        let mut d = DocView::new(sum, &self.settings);
        d.demo_file = self.demo;
        if page > 0 {
            d.go_to(page);
        }
        self.show_doc = Some(d.id);
        self.docs.push(d);
        if self.modal_open() {
            self.after_open = None;
            return;
        }
        self.show_waiting();
        match self.after_open.take() {
            Some(AfterOpen::Dialog(name)) => self.open_dialog(name),
            Some(AfterOpen::Tool(t)) => {
                if let Some(d) = self.docs.last_mut() {
                    d.set_tool(t);
                }
            }
            None => {}
        }
    }

    pub fn current(&self) -> Option<&DocView> {
        self.docs.get(self.active)
    }

    pub fn current_mut(&mut self) -> Option<&mut DocView> {
        self.docs.get_mut(self.active)
    }

    pub fn pick_and_open(&mut self) {
        let mut dlg = rfd::FileDialog::new().add_filter("PDF documents", &["pdf"]).add_filter("Pictures", &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]);
        if let Some(dir) = &self.settings.last_folder {
            dlg = dlg.set_directory(dir);
        }
        if let Some(files) = dlg.pick_files() {
            if let Some(dir) = files.first().and_then(|f| f.parent()) {
                self.settings.last_folder = Some(dir.to_path_buf());
            }
            for f in files {
                self.open_path(f, String::new());
            }
        } else {
            self.after_open = None;
        }
    }

    /// Writes bytes to a file safely (temporary file, then rename).
    pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
        crate::sys::write_atomic(path, bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))
    }

    pub fn save(&mut self, idx: usize, save_as: bool) {
        if self.demo {
            self.demo_toast();
            return;
        }
        self.commit_field(idx);
        let Some(d) = self.docs.get(idx) else { return };
        let (id, name) = (d.id, d.sum.name.clone());
        let target = match (&d.sum.path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => self.ask_save_path(&name, "pdf", Some(id)),
        };
        let Some(path) = target else { return };
        self.save_to(id, path, false);
    }

    pub fn save_to(&self, id: DocId, path: PathBuf, then_close: bool) {
        self.job(
            move |s| {
                let r = s.bytes(id).and_then(|b| App::write_file(&path, &b));
                if r.is_ok() {
                    s.saved(id, path.clone());
                }
                (r.map(|_| path), s.summary(id))
            },
            move |app, (r, sum)| {
                if let Some(sum) = sum {
                    app.update_summary(sum);
                }
                match r {
                    Ok(p) => {
                        let pages = app.docs.iter().find(|d| d.id == id).map(|d| (d.page, d.sum.pages.len())).unwrap_or((0, 0));
                        app.settings.touch_recent(&p, pages.0, pages.1);
                        app.toast(format!("Saved {}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()), false);
                        let marks = app.docs.iter().find(|d| d.id == id).map(|d| d.marks.len()).unwrap_or(0);
                        if marks > 0 {
                            app.toast(format!("{marks} areas are marked for redaction but not removed yet: the saved file still contains them. Press Apply redaction, then save again."), true);
                        }
                        // Not if something was changed while it was being written.
                        let clean = app.docs.iter().any(|d| d.id == id && !d.sum.dirty);
                        if then_close && clean {
                            app.close_doc_now(id);
                        } else if then_close {
                            app.quitting = false;
                        }
                    }
                    Err(e) => {
                        app.quitting = false;
                        app.toast(e, true);
                    }
                }
            },
        );
    }

    /// Asks where to save. A file open in another tab is refused: that tab
    /// would go on showing the old content and could write it back later.
    /// `own`: the document being saved, which may replace its own file.
    pub fn ask_save_path(&mut self, name: &str, ext: &str, own: Option<DocId>) -> Option<PathBuf> {
        let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "document".into());
        let mut dlg = rfd::FileDialog::new().set_file_name(format!("{stem}.{ext}"));
        dlg = match ext {
            "pdf" => dlg.add_filter("PDF document", &["pdf"]),
            "txt" => dlg.add_filter("Text", &["txt"]),
            _ => dlg,
        };
        if let Some(dir) = &self.settings.last_folder {
            dlg = dlg.set_directory(dir);
        }
        let path = dlg.save_file()?;
        if let Some(name) = self.open_elsewhere(&path, own) {
            self.toast(format!("{name} is open in another tab. Close it there first, or choose another name."), true);
            return None;
        }
        Some(path)
    }

    fn open_elsewhere(&self, path: &Path, own: Option<DocId>) -> Option<String> {
        self.docs.iter().find(|d| Some(d.id) != own && d.sum.path.as_deref().is_some_and(|p| same_path(p, path))).map(|d| d.sum.name.clone())
    }

    pub fn ask_folder(&self) -> Option<PathBuf> {
        let mut dlg = rfd::FileDialog::new();
        if let Some(dir) = &self.settings.last_folder {
            dlg = dlg.set_directory(dir);
        }
        dlg.pick_folder()
    }

    /// Asks before closing a changed document.
    pub fn close_doc(&mut self, idx: usize) {
        self.commit_field(idx);
        let Some(d) = self.docs.get(idx) else { return };
        if d.sum.dirty && !self.demo {
            self.dialog = Some(Dialog::ConfirmClose { id: d.id, name: d.sum.name.clone(), quit: false });
        } else {
            let id = d.id;
            self.close_doc_now(id);
        }
    }

    pub fn close_doc_now(&mut self, id: DocId) {
        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
            let d = self.docs.remove(i);
            if let Some(p) = &d.sum.path {
                self.settings.touch_recent(p, d.page, d.sum.pages.len());
            }
            self.engine.run(move |s| s.close(id));
            self.textures.retain(|k, _| k.doc != id);
            if self.active >= self.docs.len() {
                self.active = self.docs.len().saturating_sub(1);
            }
            if self.docs.is_empty() && self.tab == Tab::Viewer {
                self.tab = Tab::Home;
            }
        }
        if self.quitting {
            self.continue_quit();
        }
    }

    /// Closes the open dialog without doing what it asks about.
    pub fn dismiss_dialog(&mut self) {
        match self.dialog.take() {
            Some(Dialog::ConfirmClose { quit: true, .. }) => self.quitting = false,
            Some(Dialog::Password { .. }) => self.after_open = None,
            _ => {}
        }
    }

    fn continue_quit(&mut self) {
        if let Some(d) = self.docs.iter().find(|d| d.sum.dirty) {
            self.dialog = Some(Dialog::ConfirmClose { id: d.id, name: d.sum.name.clone(), quit: true });
        } else {
            self.remember_open_pages();
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn remember_open_pages(&mut self) {
        let list: Vec<(PathBuf, usize, usize)> = self.docs.iter().filter_map(|d| d.sum.path.clone().map(|p| (p, d.page, d.sum.pages.len()))).collect();
        for (p, page, n) in list.into_iter().rev() {
            self.settings.touch_recent(&p, page, n);
        }
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.about_open || self.busy.is_some()
    }

    // ----------------------------------------------------------------------------------
    // Demo
    // ----------------------------------------------------------------------------------

    fn start_demo(&mut self, view: &str) {
        match crate::demo::write_demo_files() {
            Ok(files) => {
                if let Some(dir) = files.first().and_then(|f| f.parent()) {
                    crate::demo::clean_old(dir);
                    self.demo_dir = Some(dir.to_path_buf());
                }
                let order: Vec<usize> = match view {
                    "kurdish" => vec![1, 0, 2, 3],
                    "forms" | "sign" => vec![3, 0, 1, 2],
                    "redact" => vec![2, 0, 1, 3],
                    _ => vec![0, 1, 2, 3],
                };
                for i in order {
                    if let Some(f) = files.get(i) {
                        self.open_path(f.clone(), String::new());
                    }
                }
                for f in &files {
                    self.settings.touch_recent(f, 0, 0);
                }
                self.merge_add(files.iter().take(3).cloned().collect());
                self.batch.files = files.clone();
                self.batch.files.truncate(4);
                if files.len() >= 5 {
                    self.compare.a = Some(files[0].clone());
                    self.compare.b = Some(files[4].clone());
                }
            }
            Err(e) => self.toast(format!("The demo files could not be made: {e}"), true),
        }
        self.pending_view = Some(view.to_string());
    }

    // ----------------------------------------------------------------------------------
    // Screenshots
    // ----------------------------------------------------------------------------------

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frames += 1;
        if shot.frames == 1 {
            ctx.set_pixels_per_point(1.0);
        }
        if shot.frames == 3 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(1280.0, 800.0)));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            if let Some(parent) = shot.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = image::save_buffer(&shot.path, image.as_raw(), w as u32, h as u32, image::ColorType::Rgba8) {
                eprintln!("screenshot failed: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = None;
            return;
        }
        // Wait until the documents are open and drawn.
        let settled = self.opening == 0 && self.busy.is_none() && !self.compare.running && self.pending_view.is_none() && self.engine.tiles.lock().map(|q| q.wanted.is_empty() && q.in_transit.is_empty()).unwrap_or(true);
        if settled {
            shot.settled += 1;
        } else {
            shot.settled = 0;
        }
        if !shot.requested && ((shot.frames > 40 && shot.settled > 15) || shot.frames > 600) {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    // ----------------------------------------------------------------------------------
    // Frame: header and navigation
    // ----------------------------------------------------------------------------------

    fn header(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::TopBottomPanel::top("header")
            .exact_height(64.0)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(18, 0)))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(full.x_range().expand(18.0), full.bottom(), Stroke::new(1.0_f32, p.border));
                ui.horizontal_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(logo.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    ui.add_space(2.0);
                    ui.label(RichText::new("PDFKitForge").font(semibold(19.0)));
                    if self.demo {
                        widgets::badge(ui, "DEMO", p.info).on_hover_text("Invented documents. Nothing on this PC is read or changed.");
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Icon::INFO, "About PDFKitForge").clicked() {
                            self.about_open = true;
                        }
                        ui.add_space(6.0);
                        widgets::badge(ui, &Icon::LOCK.with("Offline: nothing is uploaded"), p.ok)
                            .on_hover_text("PDFKitForge works on this PC only. Your documents never leave it.");
                        if self.opening > 0 {
                            ui.add_space(10.0);
                            ui.label(RichText::new("Opening…").color(p.muted));
                            ui.add(egui::Spinner::new().size(16.0).color(p.accent));
                        }
                    });
                });
            });
    }

    fn rail(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::SidePanel::left("rail")
            .exact_width(196.0)
            .resizable(false)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(10, 14)))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().vline(full.right() + 10.0, full.y_range().expand(14.0), Stroke::new(1.0_f32, p.border));
                ui.spacing_mut().item_spacing.y = 4.0;
                let items: [(Tab, Icon, &str, Option<usize>); 6] = [
                    (Tab::Home, Icon::HOME, "Home", None),
                    (Tab::Viewer, Icon::DOCUMENT, "Documents", Some(self.docs.len())),
                    (Tab::Merge, Icon::MERGE, "Merge", Some(self.merge.items.len())),
                    (Tab::Batch, Icon::BATCH, "Batch", None),
                    (Tab::Compare, Icon::COMPARE, "Compare", None),
                    (Tab::Settings, Icon::SETTINGS, "Settings", None),
                ];
                for (tab, icon, label, count) in items {
                    if tab == Tab::Settings {
                        ui.add_space(8.0);
                        widgets::divider(ui);
                        ui.add_space(8.0);
                    }
                    let active = self.tab == tab;
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    if active {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), p.selected);
                        let bar = Rect::from_min_size(rect.left_center() - vec2(0.0, 9.0), vec2(3.0, 18.0));
                        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), p.hover);
                    }
                    let fg = if active { p.text } else { p.muted };
                    ui.painter().text(rect.left_center() + vec2(24.0, 0.0), Align2::CENTER_CENTER, icon.glyph(), regular(16.0), if active { p.accent } else { fg });
                    ui.painter().text(rect.left_center() + vec2(46.0, -1.0), Align2::LEFT_CENTER, label, if active { semibold(14.5) } else { regular(14.5) }, fg);
                    if let Some(n) = count.filter(|n| *n > 0) {
                        ui.painter().text(rect.right_center() - vec2(12.0, 1.0), Align2::RIGHT_CENTER, n.to_string(), regular(12.5), p.faint);
                    }
                    if resp.clicked() {
                        self.tab = tab;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).size(12.0).color(p.faint));
                    });
                    ui.add_space(4.0);
                    let dirty = self.docs.iter().filter(|d| d.sum.dirty).count();
                    if !self.docs.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                            let (color, text) = match dirty {
                                0 => (p.ok, "All changes saved".to_string()),
                                1 => (p.warn, "1 document has changes".to_string()),
                                n => (p.warn, format!("{n} documents have changes")),
                            };
                            ui.painter().circle_filled(dot.center(), 4.0, color);
                            ui.label(RichText::new(text).size(12.0).color(p.muted));
                        });
                    }
                });
            });
    }

    // ----------------------------------------------------------------------------------
    // Keyboard and drag and drop
    // ----------------------------------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (open, save, save_as, print, close, next_tab, escape, undo, redo, find) = ctx.input(|i| {
            let c = i.modifiers.command;
            (
                c && i.key_pressed(Key::O),
                c && !i.modifiers.shift && i.key_pressed(Key::S),
                c && i.modifiers.shift && i.key_pressed(Key::S),
                c && i.key_pressed(Key::P),
                c && i.key_pressed(Key::W),
                c && i.key_pressed(Key::Tab),
                i.key_pressed(Key::Escape),
                c && !i.modifiers.shift && i.key_pressed(Key::Z),
                (c && i.key_pressed(Key::Y)) || (c && i.modifiers.shift && i.key_pressed(Key::Z)),
                c && i.key_pressed(Key::F),
            )
        });
        if escape {
            if self.busy.is_some() {
                // Long tasks are stopped with their button, not by accident.
            } else if self.presenting {
                self.presenting = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            } else if self.dialog.as_ref().map(|d| d.closable()).unwrap_or(false) {
                self.dismiss_dialog();
            } else if self.about_open {
                self.about_open = false;
            } else if let Some(d) = self.current_mut() {
                d.escape();
            }
            return;
        }
        if self.modal_open() {
            return;
        }
        if open {
            self.pick_and_open();
        }
        if self.tab == Tab::Viewer && !self.docs.is_empty() {
            if save {
                self.save(self.active, false);
            }
            if save_as {
                self.save(self.active, true);
            }
            if print {
                self.print_current();
            }
            if close {
                self.close_doc(self.active);
            }
            if next_tab && !self.docs.is_empty() {
                self.active = (self.active + 1) % self.docs.len();
            }
            if undo && !ctx.wants_keyboard_input() {
                self.undo(true);
            }
            if redo && !ctx.wants_keyboard_input() {
                self.undo(false);
            }
            if find {
                if let Some(d) = self.current_mut() {
                    d.side = super::doc::SideTab::Search;
                    d.show_side = true;
                    d.focus_search = true;
                }
            }
        }
    }

    pub fn undo(&mut self, undo: bool) {
        self.commit_field(self.active);
        let Some(d) = self.current() else { return };
        let id = d.id;
        self.change_starts(id);
        self.job(
            move |s| {
                let r = if undo { s.undo(id) } else { s.redo(id) };
                (r, s.summary(id))
            },
            move |app, (r, sum)| {
                app.change_ends(id, sum);
                match r {
                    Ok(true) => app.drop_marks(id),
                    Ok(false) => app.toast(if undo { "Nothing to undo." } else { "Nothing to redo." }, false),
                    Err(e) => app.toast(e, true),
                }
            },
        );
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            match self.tab {
                Tab::Merge => self.merge_add(dropped),
                Tab::Batch => self.batch_add(dropped),
                Tab::Compare => self.compare_drop(dropped),
                Tab::Viewer if self.current().map(|d| d.tool == Tool::Organise).unwrap_or(false) => self.organise_insert_files(dropped),
                _ => {
                    for f in dropped {
                        if Self::is_pdf(&f) || Self::is_image(&f) {
                            self.open_path(f, String::new());
                        } else {
                            self.toast(format!("{} is not a PDF or a picture.", f.display()), true);
                        }
                    }
                }
            }
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering {
            let p = pal_ctx(ctx);
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-overlay")));
            painter.rect_filled(screen, 0, Color32::from_black_alpha(150));
            let inner = screen.shrink(28.0);
            painter.rect(inner, CornerRadius::same(20), p.accent.gamma_multiply(0.12), Stroke::new(2.0_f32, p.accent), egui::StrokeKind::Inside);
            painter.text(inner.center() - vec2(0.0, 24.0), Align2::CENTER_CENTER, Icon::UPLOAD.glyph(), regular(44.0), p.accent);
            let (title, sub) = match self.tab {
                Tab::Merge => ("Drop to add to the merge list", "PDFs and pictures"),
                Tab::Batch => ("Drop to add to the batch", "PDF files"),
                Tab::Compare => ("Drop two PDFs to compare", "The first two files are used"),
                Tab::Viewer if self.current().map(|d| d.tool == Tool::Organise).unwrap_or(false) => ("Drop to insert pages", "PDFs and pictures go after the selected page"),
                _ => ("Drop to open", "PDFs and pictures"),
            };
            painter.text(inner.center() + vec2(0.0, 26.0), Align2::CENTER_CENTER, title, semibold(24.0), Color32::WHITE);
            painter.text(inner.center() + vec2(0.0, 56.0), Align2::CENTER_CENTER, sub, regular(14.0), Color32::from_gray(220));
        }
    }

    fn poll_handoff(&mut self) {
        if self.demo || self.last_poll.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_poll = Instant::now();
        let notes = handoff::drain(&settings::app_dir());
        if notes.is_empty() {
            return;
        }
        let mut merge = Vec::new();
        for (intent, path) in notes {
            match intent {
                Intent::Open => self.open_path(path, String::new()),
                Intent::Merge => merge.push(path),
                Intent::Show => {}
            }
        }
        if !merge.is_empty() {
            self.merge_add(merge);
            self.tab = Tab::Merge;
        }
        if self.ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn save_settings_if_changed(&mut self) {
        if self.settings != self.saved_settings {
            if !self.demo && self.shot.is_none() {
                let _ = self.settings.save(&settings::app_dir());
            }
            if self.settings.theme != self.saved_settings.theme {
                theme::apply_choice(&self.ctx, self.settings.theme);
            }
            self.saved_settings = self.settings.clone();
        }
    }

    // ----------------------------------------------------------------------------------
    // About and toasts
    // ----------------------------------------------------------------------------------

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("about"))
            .frame(Frame::new().fill(p.card).stroke(Stroke::new(1.0_f32, p.border)).corner_radius(CornerRadius::same(16)).inner_margin(Margin::same(28)))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(logo.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("PDFKitForge").font(semibold(26.0)));
                    ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(p.muted));
                    ui.add_space(10.0);
                    ui.add(egui::Label::new("Read, organise, annotate, fill, sign and protect PDFs, all on your own PC.").wrap());
                    ui.add_space(10.0);
                    ui.label(RichText::new("Developed by Zheer Khalid").font(semibold(15.0)));
                    ui.add_space(2.0);
                    ui.hyperlink_to(RichText::new("zheer.dev").color(p.accent), "https://zheer.dev");
                    ui.hyperlink_to(RichText::new("github.com/zheerkhalid/pdfkitforge").color(p.accent), "https://github.com/zheerkhalid/pdfkitforge");
                    ui.add_space(10.0);
                    ui.label(RichText::new("Free and open source under the MIT License. Pages are drawn by PDFium (BSD-3-Clause); see NOTICE for all licences.").size(12.0).color(p.faint));
                    ui.add_space(14.0);
                    if widgets::primary_button(ui, "Close", true).clicked() {
                        close = true;
                    }
                });
            });
        if close || modal.should_close() {
            self.about_open = false;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.born.elapsed().as_secs_f32() < if t.error { 8.0 } else { 4.0 });
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = pal_ctx(ctx);
        egui::Area::new(egui::Id::new("toasts")).anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -18.0)).order(egui::Order::Tooltip).show(ctx, |ui| {
            ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                for t in self.toasts.iter().rev().take(4) {
                    let color = if t.error { p.danger } else { p.accent };
                    Frame::new()
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(440.0);
                            ui.horizontal(|ui| {
                                let icon = if t.error { Icon::ERROR } else { Icon::DONE };
                                ui.label(RichText::new(icon.glyph()).color(color));
                                ui.add(egui::Label::new(t.text.as_str()).wrap());
                            });
                        });
                }
            });
        });
    }

    fn busy_ui(&mut self, ctx: &egui::Context) {
        let Some(b) = &self.busy else { return };
        let p = pal_ctx(ctx);
        egui::Modal::new(egui::Id::new("busy"))
            .frame(widgets::modal_frame(&p))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Spinner::new().size(30.0).color(p.accent));
                    ui.add_space(8.0);
                    ui.label(RichText::new(&b.title).font(semibold(16.0)));
                    if b.total > 0 {
                        ui.add_space(6.0);
                        ui.add(egui::ProgressBar::new(b.done as f32 / b.total as f32).text(format!("{} of {}", b.done, b.total)));
                    }
                    if let Some(stop) = &b.stop {
                        ui.add_space(10.0);
                        if stop.load(Ordering::Relaxed) {
                            ui.label(RichText::new("Stopping…").color(p.muted));
                        } else if widgets::ghost_button(ui, "Stop").clicked() {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                });
            });
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// The message that carries the result of background work to the window.
fn answer<R: Send + 'static>(work: std::panic::AssertUnwindSafe<impl FnOnce() -> R>, then: impl FnOnce(&mut App, R) + Send + 'static, failed: fn(&mut App)) -> Msg {
    match std::panic::catch_unwind(work) {
        Ok(r) => Msg::Call(Box::new(move |app: &mut App| then(app, r))),
        Err(_) => Msg::Call(Box::new(failed)),
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    if let (Ok(x), Ok(y)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return x == y;
    }
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.frame_no += 1;
        if self.hwnd == 0 {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = frame.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    self.hwnd = w.hwnd.get();
                }
            }
        }
        self.drain_messages();
        self.handle_screenshot(ctx);
        self.poll_handoff();
        self.commit_hidden_fields();
        self.handle_keys(ctx);
        self.show_waiting();
        if !self.modal_open() {
            if let Some(path) = self.passwords.pop_front() {
                self.dialog = Some(Dialog::password(path));
            }
        }
        if let Some(view) = self.pending_view.clone() {
            if self.opening == 0 {
                self.pending_view = None;
                self.apply_view(&view);
            }
        }

        // Closing the window with unsaved changes asks first.
        if self.busy.is_none() {
            self.close_asked = false;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.demo && self.shot.is_none() {
            self.commit_all_fields();
            if self.busy.is_some() && !self.close_asked {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_asked = true;
                self.toast("Still working. Close the window again to stop anyway.", true);
            } else if self.busy.is_none() && self.docs.iter().any(|d| d.sum.dirty) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                // Already quitting without a question on screen: a file is
                // being saved right now, and the window closes after that.
                if !self.quitting {
                    self.quitting = true;
                    self.continue_quit();
                }
            } else {
                self.remember_open_pages();
                let _ = self.settings.save(&settings::app_dir());
            }
        }

        if self.presenting {
            self.presentation(ctx);
        } else {
            self.header(ctx);
            self.rail(ctx);
            let p = pal_ctx(ctx);
            match self.tab {
                Tab::Viewer if !self.docs.is_empty() => self.viewer(ctx),
                tab => {
                    egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(24, 18))).show(ctx, |ui| match tab {
                        Tab::Merge => self.merge_page(ui),
                        Tab::Batch => self.batch_page(ui),
                        Tab::Compare => self.compare_page(ui),
                        Tab::Settings => self.settings_page(ui),
                        _ => self.home_page(ui),
                    });
                }
            }
        }

        self.dialogs(ctx);
        self.about_dialog(ctx);
        self.busy_ui(ctx);
        self.handle_drop(ctx);
        self.toasts_ui(ctx);
        self.evict_textures();
        self.save_settings_if_changed();
        if !self.demo {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.shot.is_some() {
            raw_input.events.retain(|e| {
                !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. })
            });
            raw_input.events.push(egui::Event::PointerGone);
            raw_input.hovered_files.clear();
            raw_input.dropped_files.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A crash in background work used to leave the window waiting forever.
    #[test]
    fn a_crash_still_gives_an_answer() {
        let ran = Arc::new(AtomicBool::new(false));
        let r2 = ran.clone();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let m = answer(std::panic::AssertUnwindSafe(|| -> i32 { panic!("damaged file") }), move |_: &mut App, _| r2.store(true, Ordering::Relaxed), App::task_failed);
        std::panic::set_hook(hook);
        assert!(matches!(m, Msg::Call(_)));
        assert!(!ran.load(Ordering::Relaxed));
    }

    #[test]
    fn the_same_file_is_recognised() {
        let dir = std::env::temp_dir().join(format!("pkf-same-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let f = dir.join("Report.pdf");
        std::fs::write(&f, b"x").unwrap();
        assert!(same_path(&f, &dir.join("REPORT.PDF")));
        assert!(same_path(&f, &dir.join("sub").join("..").join("Report.pdf")));
        assert!(!same_path(&f, &dir.join("Other.pdf")));
        assert!(same_path(Path::new("Z:\\gone\\a.pdf"), Path::new("z:\\gone\\A.pdf")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
