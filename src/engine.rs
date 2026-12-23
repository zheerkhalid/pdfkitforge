//! The worker thread that owns the open documents.
//!
//! PDFium is not thread-safe, so every document lives on this one thread.
//! The window sends it jobs (closures that get the [`Store`]) and a list of
//! page tiles it would like to see; the thread runs jobs first, then renders
//! tiles, and posts the results back to the window.

use crate::pdfium::{self, Document, OpenError, PageGeom, RenderOpts, RenderRequest, Rgba};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type DocId = u64;

/// Undo keeps at most this many steps and this many bytes per document.
const UNDO_STEPS: usize = 30;
const UNDO_BYTES: usize = 400 * 1024 * 1024;

/// A document open in the program.
pub struct OpenDoc {
    pub doc: Document,
    pub path: Option<PathBuf>,
    pub name: String,
    pub password: String,
    /// Changed since it was opened or saved.
    pub dirty: bool,
    /// One number per page; it changes when the page changes.
    pub page_versions: Vec<u64>,
    /// Nothing was changed since these bytes were read: they can be written
    /// out again exactly as they are.
    pristine: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// An earlier or later state of a document, with the password that opens it.
struct Step {
    bytes: Vec<u8>,
    password: String,
}

impl OpenDoc {
    /// The document as a file. An unchanged document gives the very bytes it
    /// was read from, and changes to a signed one are added at the end:
    /// rewriting either would break its digital signatures.
    fn current(&self) -> Result<Vec<u8>, String> {
        if self.pristine && !self.doc.source().is_empty() {
            return Ok(self.doc.source().to_vec());
        }
        if !self.doc.signatures().is_empty() {
            if let Ok(b) = self.doc.save_added() {
                if Document::open(b.clone(), &self.password).is_ok_and(|d| d.page_count() == self.doc.page_count()) {
                    return Ok(b);
                }
            }
        }
        self.doc.save(false)
    }

    fn step(&self) -> Result<Step, String> {
        Ok(Step { bytes: self.current()?, password: self.password.clone() })
    }

    /// Goes to another state. If that fails, everything stays as it is.
    fn go_to(&mut self, s: &Step) -> Result<(), String> {
        self.doc = reopen(s.bytes.clone(), &s.password)?;
        self.password = s.password.clone();
        self.pristine = true;
        Ok(())
    }
}

/// What the window knows about a document.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub id: DocId,
    pub path: Option<PathBuf>,
    pub name: String,
    pub pages: Vec<PageGeom>,
    pub labels: Vec<String>,
    pub page_versions: Vec<u64>,
    pub outline: Vec<pdfium::Outline>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub encrypted: bool,
    pub password: String,
    pub permissions: u32,
    pub has_forms: bool,
    pub signatures: usize,
    pub version: Option<i32>,
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub producer: String,
    pub created: String,
    pub modified: String,
}

/// Text, links, annotations and fields of one page.
#[derive(Clone, Debug, Default)]
pub struct PageData {
    pub chars: Vec<pdfium::TextChar>,
    pub links: Vec<pdfium::Link>,
    pub annots: Vec<crate::pdf::annot::Info>,
    pub fields: Vec<pdfium::Field>,
    /// The text was dropped to save memory (the rest is kept); load the page
    /// again before using `chars`.
    pub light: bool,
}

/// The open documents (lives on the worker thread).
#[derive(Default)]
pub struct Store {
    pub docs: HashMap<DocId, OpenDoc>,
    next: DocId,
    stamp: u64,
}

fn reopen(bytes: Vec<u8>, password: &str) -> Result<Document, String> {
    let mut d = Document::open(bytes, password).map_err(|e| e.to_string())?;
    if d.form_type() != 0 {
        d.init_forms();
    }
    Ok(d)
}

impl Store {
    fn bump(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    /// Opens bytes as a new document.
    pub fn open(&mut self, bytes: Vec<u8>, password: &str, path: Option<PathBuf>, name: &str) -> Result<DocId, OpenError> {
        let mut doc = Document::open(bytes, password)?;
        if doc.form_type() != 0 {
            doc.init_forms();
        }
        self.next += 1;
        let id = self.next;
        let n = doc.page_count();
        let v = self.bump();
        self.docs.insert(
            id,
            OpenDoc { doc, path, name: name.to_string(), password: password.to_string(), dirty: false, page_versions: vec![v; n], pristine: true, undo: Vec::new(), redo: Vec::new() },
        );
        Ok(id)
    }

    pub fn get(&self, id: DocId) -> Result<&OpenDoc, String> {
        self.docs.get(&id).ok_or_else(|| "The document was closed.".to_string())
    }

    pub fn get_mut(&mut self, id: DocId) -> Result<&mut OpenDoc, String> {
        self.docs.get_mut(&id).ok_or_else(|| "The document was closed.".to_string())
    }

    pub fn close(&mut self, id: DocId) {
        self.docs.remove(&id);
    }

    /// The current bytes of a document (password protection kept).
    pub fn bytes(&self, id: DocId) -> Result<Vec<u8>, String> {
        self.get(id)?.current()
    }

    /// The current bytes without password protection (for byte-level work).
    pub fn plain_bytes(&self, id: DocId) -> Result<Vec<u8>, String> {
        self.get(id)?.doc.save(true)
    }

    fn mark_changed(&mut self, id: DocId, pages: Option<&[usize]>) {
        let v = self.bump();
        if let Some(d) = self.docs.get_mut(&id) {
            let n = d.doc.page_count();
            match pages {
                Some(list) if d.page_versions.len() == n => {
                    for &p in list {
                        if p < n {
                            d.page_versions[p] = v;
                        }
                    }
                }
                _ => d.page_versions = vec![v; n],
            }
            d.dirty = true;
        }
    }

    fn push_undo(d: &mut OpenDoc, snapshot: Step) {
        d.undo.push(snapshot);
        d.redo.clear();
        while d.undo.len() > UNDO_STEPS || (d.undo.len() > 1 && d.undo.iter().map(|s| s.bytes.len()).sum::<usize>() > UNDO_BYTES) {
            d.undo.remove(0);
        }
    }

    /// Changes a document in place with an undo step. `pages`: the pages
    /// that change (None: the page list itself changes). If `f` fails, the
    /// document is put back as it was.
    pub fn edit<T>(&mut self, id: DocId, pages: Option<&[usize]>, f: impl FnOnce(&mut Document) -> Result<T, String>) -> Result<T, String> {
        let d = self.get_mut(id)?;
        let snapshot = d.step()?;
        let r = crate::pdf::guarded("Changing the document", || f(&mut d.doc));
        match r {
            Ok(v) => {
                d.pristine = false;
                Self::push_undo(d, snapshot);
                self.mark_changed(id, pages);
                Ok(v)
            }
            Err(e) => {
                // Back to the state before, which is not a change.
                d.go_to(&snapshot)?;
                Err(e)
            }
        }
    }

    /// Replaces the whole document with new bytes (with an undo step).
    pub fn replace(&mut self, id: DocId, bytes: Vec<u8>, password: &str) -> Result<(), String> {
        let d = self.get_mut(id)?;
        let snapshot = d.step()?;
        d.go_to(&Step { bytes, password: password.to_string() })?;
        Self::push_undo(d, snapshot);
        self.mark_changed(id, None);
        Ok(())
    }

    pub fn undo(&mut self, id: DocId) -> Result<bool, String> {
        let d = self.get_mut(id)?;
        let Some(prev) = d.undo.last() else { return Ok(false) };
        let now = d.step()?;
        let prev = Step { bytes: prev.bytes.clone(), password: prev.password.clone() };
        d.go_to(&prev)?;
        d.undo.pop();
        d.redo.push(now);
        self.mark_changed(id, None);
        Ok(true)
    }

    pub fn redo(&mut self, id: DocId) -> Result<bool, String> {
        let d = self.get_mut(id)?;
        let Some(next) = d.redo.last() else { return Ok(false) };
        let now = d.step()?;
        let next = Step { bytes: next.bytes.clone(), password: next.password.clone() };
        d.go_to(&next)?;
        d.redo.pop();
        d.undo.push(now);
        self.mark_changed(id, None);
        Ok(true)
    }

    /// Marks the document as saved under `path`.
    pub fn saved(&mut self, id: DocId, path: PathBuf) {
        if let Some(d) = self.docs.get_mut(&id) {
            d.name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            d.path = Some(path);
            d.dirty = false;
        }
    }

    pub fn summary(&self, id: DocId) -> Option<Summary> {
        let d = self.docs.get(&id)?;
        let doc = &d.doc;
        let n = doc.page_count();
        let mut pages = Vec::with_capacity(n);
        for i in 0..n {
            match doc.page(i) {
                Ok(p) => pages.push(p.geom()),
                Err(_) => pages.push(PageGeom { width: 612.0, height: 792.0, rotation: 0, bbox: pdfium::PdfRect::new(0.0, 0.0, 612.0, 792.0) }),
            }
        }
        Some(Summary {
            id,
            path: d.path.clone(),
            name: d.name.clone(),
            labels: (0..n).map(|i| doc.page_label(i)).collect(),
            pages,
            page_versions: d.page_versions.clone(),
            outline: doc.outline(5000),
            dirty: d.dirty,
            can_undo: !d.undo.is_empty(),
            can_redo: !d.redo.is_empty(),
            encrypted: doc.is_encrypted(),
            password: d.password.clone(),
            permissions: doc.permissions(),
            has_forms: doc.form_type() != 0,
            signatures: doc.signatures().len(),
            version: doc.file_version(),
            title: doc.meta("Title"),
            author: doc.meta("Author"),
            subject: doc.meta("Subject"),
            keywords: doc.meta("Keywords"),
            creator: doc.meta("Creator"),
            producer: doc.meta("Producer"),
            created: doc.meta("CreationDate"),
            modified: doc.meta("ModDate"),
        })
    }

    pub fn page_data(&self, id: DocId, page: usize) -> Result<PageData, String> {
        let d = self.get(id)?;
        let p = d.doc.page(page)?;
        let chars = p.text().map(|t| t.chars()).unwrap_or_default();
        Ok(PageData {
            chars,
            links: p.links(),
            annots: crate::pdf::annot::list(&p),
            fields: if d.doc.has_forms_env() { p.fields() } else { Vec::new() },
            light: false,
        })
    }
}

/// A piece of a rendered page. `tile` = None is the whole page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub doc: DocId,
    pub page: usize,
    pub version: u64,
    /// Pixels per point × 1000.
    pub scale_milli: u32,
    pub night: bool,
    pub tile: Option<(u32, u32)>,
}

pub const TILE: u32 = 768;

impl TileKey {
    pub fn scale(&self) -> f32 {
        self.scale_milli as f32 / 1000.0
    }
}

/// Tiles the window wants, and tiles on their way to it.
#[derive(Default)]
pub struct TileQueue {
    pub wanted: Vec<TileKey>,
    pub in_transit: HashSet<TileKey>,
}

pub type Job = Box<dyn FnOnce(&mut Store) + Send>;

/// The handle the window keeps.
pub struct Engine {
    jobs: Sender<Job>,
    pub tiles: Arc<Mutex<TileQueue>>,
}

impl Engine {
    /// Starts the worker. `on_tile` is called on the worker for each tile.
    pub fn start(on_tile: impl Fn(TileKey, Result<Rgba, String>) + Send + 'static) -> Engine {
        let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
        let tiles = Arc::new(Mutex::new(TileQueue::default()));
        let queue = tiles.clone();
        std::thread::Builder::new()
            .name("pdf-engine".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut store = Store::default();
                loop {
                    // Jobs first.
                    let mut ran = false;
                    loop {
                        match rx.try_recv() {
                            Ok(job) => {
                                let _g = pdfium::lock();
                                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut store)));
                                ran = true;
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                        }
                    }
                    // Then one tile.
                    let next = {
                        let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                        let mut found = None;
                        while !q.wanted.is_empty() {
                            let k = q.wanted.remove(0);
                            if !q.in_transit.contains(&k) {
                                q.in_transit.insert(k);
                                found = Some(k);
                                break;
                            }
                        }
                        found
                    };
                    if let Some(key) = next {
                        let _g = pdfium::lock();
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_tile(&store, key)))
                            .unwrap_or_else(|_| Err("The page could not be drawn.".into()));
                        drop(_g);
                        on_tile(key, r);
                        continue;
                    }
                    if ran {
                        continue;
                    }
                    match rx.recv_timeout(Duration::from_millis(25)) {
                        Ok(job) => {
                            let _g = pdfium::lock();
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut store)));
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .expect("engine thread");
        Engine { jobs: tx, tiles }
    }

    /// Runs `job` on the worker thread.
    pub fn run(&self, job: impl FnOnce(&mut Store) + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    /// Replaces the list of wanted tiles (most important first).
    pub fn want(&self, keys: Vec<TileKey>) {
        let mut q = self.tiles.lock().unwrap_or_else(|e| e.into_inner());
        q.wanted = keys;
    }

    /// Called by the window when a tile arrived.
    pub fn arrived(&self, key: &TileKey) {
        let mut q = self.tiles.lock().unwrap_or_else(|e| e.into_inner());
        q.in_transit.remove(key);
    }
}

fn render_tile(store: &Store, key: TileKey) -> Result<Rgba, String> {
    let d = store.get(key.doc)?;
    if d.page_versions.get(key.page) != Some(&key.version) {
        return Err("stale".into());
    }
    let p = d.doc.page(key.page)?;
    let scale = key.scale();
    let full_w = (p.width() * scale).round().max(1.0) as u32;
    let full_h = (p.height() * scale).round().max(1.0) as u32;
    let region = key.tile.map(|(tx, ty)| {
        let x = tx * TILE;
        let y = ty * TILE;
        [x as i32, y as i32, TILE.min(full_w.saturating_sub(x)).max(1) as i32, TILE.min(full_h.saturating_sub(y)).max(1) as i32]
    });
    let mut img = p.render(&RenderRequest { scale, region, opts: RenderOpts::default() })?;
    if key.night {
        night(&mut img);
    }
    Ok(img)
}

/// Dark pages: brightness is inverted, colours keep their hue roughly.
pub fn night(img: &mut Rgba) {
    for px in img.pixels.as_chunks_mut::<4>().0 {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        let l = (r * 30 + g * 59 + b * 11) / 100;
        let nl = 255 - l;
        // Shift every channel by the change in lightness, then soften.
        let shift = nl - l;
        let f = |c: i32| ((c + shift).clamp(0, 255) as f32 * 0.88 + 12.0) as u8;
        px[0] = f(r);
        px[1] = f(g);
        px[2] = f(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::testutil::text_pdf;

    #[test]
    fn edit_undo_redo_and_failed_edit() {
        let _g = pdfium::lock();
        let mut s = Store::default();
        let id = s.open(text_pdf(&[&["A"], &["B"], &["C"]]), "", None, "t.pdf").unwrap();
        let v0 = s.get(id).unwrap().page_versions.clone();
        s.edit(id, Some(&[1]), |d| crate::pdf::organize::rotate(d, &[1], 1)).unwrap();
        let v1 = s.get(id).unwrap().page_versions.clone();
        assert_eq!(v0[0], v1[0]);
        assert_ne!(v0[1], v1[1]);
        assert_eq!(s.summary(id).unwrap().pages[1].rotation, 1);
        assert!(s.summary(id).unwrap().dirty);
        s.edit(id, None, |d| crate::pdf::organize::delete(d, &[0])).unwrap();
        assert_eq!(s.get(id).unwrap().doc.page_count(), 2);
        s.saved(id, PathBuf::from("t.pdf"));
        let r: Result<(), String> = s.edit(id, None, |d| {
            crate::pdf::organize::delete(d, &[0])?;
            Err("boom".into())
        });
        assert!(r.is_err());
        assert_eq!(s.get(id).unwrap().doc.page_count(), 2, "failed edit is rolled back");
        assert!(!s.summary(id).unwrap().dirty, "nothing changed, so nothing to save");
        // Bytes that cannot be opened leave the document as it is.
        assert!(s.replace(id, b"not a pdf".to_vec(), "").is_err());
        assert_eq!(s.get(id).unwrap().doc.page_count(), 2);
        assert!(s.undo(id).unwrap());
        assert_eq!(s.get(id).unwrap().doc.page_count(), 3);
        assert!(s.redo(id).unwrap());
        assert_eq!(s.get(id).unwrap().doc.page_count(), 2);
        assert!(s.undo(id).unwrap());
        assert!(s.undo(id).unwrap());
        assert!(!s.undo(id).unwrap());
        assert_eq!(s.summary(id).unwrap().pages[1].rotation, 0);
        let data = s.page_data(id, 0).unwrap();
        assert!(!data.chars.is_empty());
        let key = TileKey { doc: id, page: 0, version: s.get(id).unwrap().page_versions[0], scale_milli: 500, night: true, tile: Some((0, 0)) };
        let img = render_tile(&s, key).unwrap();
        assert_eq!(img.width, 306);
        assert!(img.pixels[0] < 60, "night mode makes white dark");
    }

    /// Undo after setting or removing a password.
    #[test]
    fn undo_crosses_a_password_change() {
        let _g = pdfium::lock();
        let mut s = Store::default();
        let id = s.open(text_pdf(&[&["A"], &["B"]]), "", None, "t.pdf").unwrap();
        let locked = crate::pdf::security::protect(&s.plain_bytes(id).unwrap(), "pw", "", Default::default()).unwrap();
        s.replace(id, locked, "pw").unwrap();
        s.edit(id, None, |d| crate::pdf::organize::delete(d, &[0])).unwrap();
        for _ in 0..2 {
            assert!(Document::open(s.bytes(id).unwrap(), "").is_err());
            assert!(s.undo(id).unwrap() && s.undo(id).unwrap());
            assert!(!s.summary(id).unwrap().encrypted);
            assert!(s.redo(id).unwrap() && s.redo(id).unwrap());
            assert_eq!(s.get(id).unwrap().doc.page_count(), 1);
        }
    }

    /// A 2000-page file opens, summarises, searches and renders a thumbnail
    /// in reasonable time.
    #[test]
    fn large_document_stays_fast() {
        use std::time::Instant;
        let _g = pdfium::lock();
        let lines: Vec<String> = (0..30).map(|i| format!("Line {i}: quarterly figures, region north, account {:06}", i * 7919)).collect();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let pages: Vec<&[&str]> = (0..2000).map(|_| refs.as_slice()).collect();
        let bytes = text_pdf(&pages);
        let mut s = Store::default();
        let t = Instant::now();
        let id = s.open(bytes, "", None, "big.pdf").unwrap();
        let open = t.elapsed();
        let t = Instant::now();
        let sum = s.summary(id).unwrap();
        let summary = t.elapsed();
        assert_eq!(sum.pages.len(), 2000);
        let t = Instant::now();
        let opts = crate::pdf::search::Options::default();
        let mut hits = 0;
        for pg in 0..2000 {
            let data = s.page_data(id, pg).unwrap();
            let prep = crate::pdf::search::prepare(&data.chars, &opts);
            hits += crate::pdf::search::find(&prep, "account 039595", &opts).len();
        }
        let search = t.elapsed();
        assert_eq!(hits, 2000);
        let t = Instant::now();
        let key = TileKey { doc: id, page: 1999, version: s.get(id).unwrap().page_versions[1999], scale_milli: 200, night: false, tile: None };
        render_tile(&s, key).unwrap();
        let thumb = t.elapsed();
        eprintln!("2000 pages: open {open:?}, summary {summary:?}, search {search:?}, thumbnail {thumb:?}");
        assert!(open.as_secs_f32() < 5.0 && summary.as_secs_f32() < 5.0 && search.as_secs_f32() < 30.0 && thumb.as_secs_f32() < 2.0);
    }

    #[test]
    fn worker_runs_jobs_and_tiles() {
        let (tx, rx) = channel();
        let e = Engine::start(move |k, r| {
            let _ = tx.send((k, r.map(|i| i.width)));
        });
        let (jtx, jrx) = channel();
        let bytes = text_pdf(&[&["Hello"]]);
        e.run(move |s| {
            let id = s.open(bytes, "", None, "x").unwrap();
            let v = s.get(id).unwrap().page_versions[0];
            let _ = jtx.send((id, v));
        });
        let (id, v) = jrx.recv_timeout(Duration::from_secs(10)).unwrap();
        let key = TileKey { doc: id, page: 0, version: v, scale_milli: 1000, night: false, tile: None };
        e.want(vec![key, key]);
        let (k, w) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(k, key);
        assert_eq!(w.unwrap(), 612);
        e.arrived(&k);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "a tile in transit is not drawn twice");
    }
}
