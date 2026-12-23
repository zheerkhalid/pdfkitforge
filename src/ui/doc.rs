//! One open document in the window: page layout, drawing pages from tiles,
//! text selection, search hits and the pointer tools on the page.

use super::app::Tex;
use super::theme::{pal, Icon};
use crate::engine::{DocId, PageData, Summary, TileKey, TILE};
use crate::pdf::search;
use crate::pdfium::{LinkTarget, PageGeom, PdfRect};
use crate::settings::{Settings, ZoomMode};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Hand,
    Highlight,
    Underline,
    Strike,
    Note,
    Pen,
    Rect,
    Ellipse,
    Line,
    Arrow,
    TextBox,
    Stamp,
    AddText,
    AddImage,
    WhiteOut,
    Crop,
    Redact,
    Signature,
    Organise,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Hand => "Hand",
            Tool::Highlight => "Highlight",
            Tool::Underline => "Underline",
            Tool::Strike => "Strike out",
            Tool::Note => "Note",
            Tool::Pen => "Pen",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Line => "Line",
            Tool::Arrow => "Arrow",
            Tool::TextBox => "Text box",
            Tool::Stamp => "Stamp",
            Tool::AddText => "Add text",
            Tool::AddImage => "Add picture",
            Tool::WhiteOut => "White-out",
            Tool::Crop => "Crop",
            Tool::Redact => "Redact",
            Tool::Signature => "Signature",
            Tool::Organise => "Organise pages",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Tool::Select => Icon::SELECT,
            Tool::Hand => Icon::HAND,
            Tool::Highlight => Icon::HIGHLIGHT,
            Tool::Underline => Icon::UNDERLINE,
            Tool::Strike => Icon::STRIKE,
            Tool::Note => Icon::NOTE,
            Tool::Pen => Icon::PEN,
            Tool::Rect => Icon::RECT,
            Tool::Ellipse => Icon::ELLIPSE,
            Tool::Line => Icon::LINE,
            Tool::Arrow => Icon::ARROW,
            Tool::TextBox => Icon::TEXT,
            Tool::Stamp => Icon::STAMP,
            Tool::AddText => Icon::TEXT,
            Tool::AddImage => Icon::IMAGE,
            Tool::WhiteOut => Icon::ERASE,
            Tool::Crop => Icon::CROP,
            Tool::Redact => Icon::REDACT,
            Tool::Signature => Icon::SIGN,
            Tool::Organise => Icon::GRID,
        }
    }

    /// What to do with the tool, shown under the toolbar.
    pub fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Drag across text to select it. Click links, fields and comments.",
            Tool::Hand => "Drag to move the page. Hold Space with any tool to do the same.",
            Tool::Highlight | Tool::Underline | Tool::Strike => "Drag across text (or an area of a scan) to mark it.",
            Tool::Note => "Click where the note should go.",
            Tool::Pen => "Draw with the mouse or a pen. Each stroke becomes a drawing you can move or delete.",
            Tool::Rect | Tool::Ellipse | Tool::Line | Tool::Arrow => "Drag to draw the shape.",
            Tool::TextBox => "Click where the comment box should start.",
            Tool::Stamp => "Pick a stamp above, then click on the page.",
            Tool::AddText => "Click where the text should start. It becomes part of the page.",
            Tool::AddImage => "Drag the area for the picture, then choose the file.",
            Tool::WhiteOut => "Drag over what to cover with white. This only hides it: use Redact to remove it.",
            Tool::Crop => "Drag the area to keep.",
            Tool::Redact => "Drag across text or areas to mark them, then press Apply to remove them for good.",
            Tool::Signature => "Click or drag where your signature goes.",
            Tool::Organise => "Drag pages to move them. Select pages for the buttons above.",
        }
    }

    pub fn is_markup(self) -> bool {
        matches!(self, Tool::Highlight | Tool::Underline | Tool::Strike)
    }

    pub fn drags_area(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse | Tool::Line | Tool::Arrow | Tool::AddImage | Tool::WhiteOut | Tool::Crop | Tool::Signature)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fit {
    Width,
    Page,
    Custom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SideTab {
    Pages,
    Outline,
    Search,
    Comments,
    Signatures,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSel {
    pub page: usize,
    pub a: usize,
    pub b: usize,
}

impl TextSel {
    pub fn range(&self) -> (usize, usize) {
        (self.a.min(self.b), self.a.max(self.b))
    }
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub opts: search::Options,
    /// (page, first char, last char)
    pub hits: Vec<(usize, usize, usize)>,
    pub current: usize,
    pub running: bool,
    pub searched: String,
    pub gen: u64,
}

pub enum Drag {
    Select { page: usize, start: usize },
    /// Display points on `page`.
    Area { page: usize, from: (f32, f32), to: (f32, f32), text: Option<usize> },
    Ink { page: usize, points: Vec<(f32, f32)> },
    MoveAnnot { page: usize, index: usize, from: (f32, f32), to: (f32, f32) },
    Pan,
}

/// A form field being typed into.
pub struct FieldEdit {
    pub page: usize,
    pub annot: usize,
    pub name: String,
    pub text: String,
    /// The value when editing began.
    pub before: String,
    pub rect: PdfRect,
    pub multiline: bool,
    pub focus: bool,
}

/// What the page canvas asks the window to do.
pub enum Action {
    NeedData(usize),
    Markup { page: usize, tool: Tool, boxes: Vec<PdfRect> },
    Note { page: usize, at: (f32, f32) },
    Ink { page: usize, points: Vec<(f32, f32)> },
    Shape { page: usize, tool: Tool, from: (f32, f32), to: (f32, f32) },
    TextBox { page: usize, at: (f32, f32) },
    Stamp { page: usize, at: (f32, f32) },
    AddText { page: usize, at: (f32, f32) },
    AddImage { page: usize, area: PdfRect },
    WhiteOut { page: usize, area: PdfRect },
    Crop { page: usize, area: PdfRect },
    Signature { page: usize, area: PdfRect, click: bool },
    MoveAnnot { page: usize, index: usize, dx: f32, dy: f32 },
    EditAnnot { page: usize, index: usize },
    Link(LinkTarget),
    FieldClick { page: usize, field: crate::pdfium::Field },
}

pub struct DocView {
    pub id: DocId,
    pub sum: Summary,
    pub page: usize,
    pub zoom: f32,
    pub fit: Fit,
    pub continuous: bool,
    pub two_pages: bool,
    pub pending_scroll: Option<(usize, f32)>,
    pub data: HashMap<usize, (u64, Arc<PageData>)>,
    pub data_asked: HashSet<(usize, u64)>,
    pub sel: Option<TextSel>,
    pub search: SearchState,
    pub tool: Tool,
    pub drag: Option<Drag>,
    pub annot_sel: Option<(usize, usize)>,
    pub marks: Vec<(usize, PdfRect)>,
    /// Text marked by searching, also removed from metadata, bookmarks and
    /// comments when the redaction is applied.
    pub redact_terms: Vec<(String, crate::pdf::search::Options)>,
    pub org_sel: BTreeSet<usize>,
    pub org_anchor: Option<usize>,
    pub org_drag: Option<usize>,
    pub org_size: f32,
    pub field_edit: Option<FieldEdit>,
    /// Changes on their way through the engine.
    pub pending: usize,
    pub side: SideTab,
    pub show_side: bool,
    pub focus_search: bool,
    pub checks: Option<Vec<crate::pdf::digsig::Check>>,
    pub demo_file: bool,
    /// Page rectangles in content space, from the last frame.
    pub rects: Vec<Rect>,
    pub content: Vec2,
    pub viewport: Rect,
    pub viewport_offset: Vec2,
    pub scroll_set: Option<Vec2>,
    pub outline_open: HashSet<String>,
}

/// Rounds a scale to quarter steps of a doubling, so small zoom changes
/// reuse the tiles already drawn.
pub fn quantize(scale: f32) -> u32 {
    let s = scale.clamp(0.02, 16.0);
    let q = 2f32.powf((s.log2() * 4.0).round() / 4.0);
    (q * 1000.0).round() as u32
}

impl DocView {
    pub fn new(sum: Summary, settings: &Settings) -> DocView {
        DocView {
            id: sum.id,
            page: 0,
            zoom: 1.0,
            fit: match settings.zoom_mode {
                ZoomMode::FitWidth => Fit::Width,
                ZoomMode::FitPage => Fit::Page,
                ZoomMode::Actual => Fit::Custom,
            },
            continuous: settings.continuous,
            two_pages: settings.two_pages,
            pending_scroll: None,
            data: HashMap::new(),
            data_asked: HashSet::new(),
            sel: None,
            search: SearchState::default(),
            tool: Tool::Select,
            drag: None,
            annot_sel: None,
            marks: Vec::new(),
            redact_terms: Vec::new(),
            org_sel: BTreeSet::new(),
            org_anchor: None,
            org_drag: None,
            org_size: 150.0,
            field_edit: None,
            pending: 0,
            side: if !sum.outline.is_empty() { SideTab::Outline } else { SideTab::Pages },
            show_side: settings.show_sidebar,
            focus_search: false,
            checks: None,
            demo_file: false,
            rects: Vec::new(),
            content: Vec2::ZERO,
            viewport: Rect::NOTHING,
            viewport_offset: Vec2::ZERO,
            scroll_set: None,
            outline_open: HashSet::new(),
            sum,
        }
    }

    pub fn set_summary(&mut self, mut sum: Summary) {
        sum.dirty |= self.pending > 0;
        let n = sum.pages.len();
        self.data.retain(|p, (v, _)| sum.page_versions.get(*p) == Some(v));
        self.data_asked.clear();
        if self.page >= n {
            self.page = n.saturating_sub(1);
        }
        if let Some(s) = self.sel {
            if s.page >= n || sum.page_versions.get(s.page) != self.sum.page_versions.get(s.page) {
                self.sel = None;
            }
        }
        self.org_sel.retain(|p| *p < n);
        self.annot_sel = None;
        // News about an earlier change must not take away what is being typed.
        if n != self.sum.pages.len() {
            self.field_edit = None;
        }
        if sum.page_versions != self.sum.page_versions {
            self.search.hits.clear();
            self.search.searched.clear();
        }
        if sum.signatures != self.sum.signatures || sum.page_versions != self.sum.page_versions {
            self.checks = None;
        }
        self.sum = sum;
    }

    pub fn set_tool(&mut self, t: Tool) {
        self.tool = t;
        self.drag = None;
        if t != Tool::Select {
            self.annot_sel = None;
        }
    }

    pub fn escape(&mut self) {
        if self.drag.is_some() {
            self.drag = None;
        } else if self.field_edit.is_some() {
            self.field_edit = None;
        } else if self.sel.is_some() || self.annot_sel.is_some() {
            self.sel = None;
            self.annot_sel = None;
        } else if self.tool != Tool::Select {
            self.set_tool(Tool::Select);
        }
    }

    pub fn go_to(&mut self, page: usize) {
        let page = page.min(self.sum.pages.len().saturating_sub(1));
        self.page = page;
        self.pending_scroll = Some((page, 0.0));
    }

    pub fn page_count(&self) -> usize {
        self.sum.pages.len()
    }

    pub fn geom(&self, page: usize) -> PageGeom {
        self.sum.pages[page]
    }

    pub fn version(&self, page: usize) -> u64 {
        self.sum.page_versions.get(page).copied().unwrap_or(0)
    }

    pub fn page_data(&self, page: usize) -> Option<&Arc<PageData>> {
        self.data.get(&page).filter(|(v, _)| *v == self.version(page)).map(|(_, d)| d)
    }

    /// The pages shown, for the single-page (not continuous) mode.
    fn shown_pages(&self) -> Vec<usize> {
        let n = self.page_count();
        if self.continuous {
            (0..n).collect()
        } else if self.two_pages {
            let a = self.page - self.page % 2;
            (a..(a + 2).min(n)).collect()
        } else {
            vec![self.page.min(n.saturating_sub(1))]
        }
    }

    /// Computes the zoom for the fit modes and the page rectangles.
    pub fn layout(&mut self, avail: Vec2) {
        let n = self.page_count();
        let gap = 14.0;
        let margin = 18.0;
        let shown = self.shown_pages();
        let max_w = shown.iter().map(|&p| self.sum.pages[p].width).fold(1.0f32, f32::max);
        let max_h = shown.iter().map(|&p| self.sum.pages[p].height).fold(1.0f32, f32::max);
        let cols = if self.two_pages { 2.0 } else { 1.0 };
        match self.fit {
            Fit::Width => self.zoom = ((avail.x - 2.0 * margin - (cols - 1.0) * gap - 12.0) / (max_w * cols)).max(0.05),
            Fit::Page => {
                let zw = (avail.x - 2.0 * margin - (cols - 1.0) * gap) / (max_w * cols);
                let zh = (avail.y - 2.0 * margin) / max_h;
                self.zoom = zw.min(zh).max(0.05);
            }
            Fit::Custom => {}
        }
        let z = self.zoom;
        let mut rects = vec![Rect::NOTHING; n];
        let mut y = margin;
        let mut width = 0.0f32;
        let rows: Vec<Vec<usize>> = if self.two_pages { shown.chunks(2).map(|c| c.to_vec()).collect() } else { shown.iter().map(|&p| vec![p]).collect() };
        let row_w = |row: &Vec<usize>| row.iter().map(|&p| self.sum.pages[p].width * z).sum::<f32>() + gap * (row.len() as f32 - 1.0);
        let content_w = rows.iter().map(row_w).fold(0.0f32, f32::max) + 2.0 * margin;
        let total_w = content_w.max(avail.x);
        for row in &rows {
            let rw = row_w(row);
            let mut x = (total_w - rw) / 2.0;
            let rh = row.iter().map(|&p| self.sum.pages[p].height * z).fold(0.0f32, f32::max);
            for &p in row {
                let g = &self.sum.pages[p];
                rects[p] = Rect::from_min_size(pos2(x, y + (rh - g.height * z) / 2.0), vec2(g.width * z, g.height * z));
                x += g.width * z + gap;
            }
            y += rh + gap;
            width = width.max(total_w);
        }
        self.rects = rects;
        self.content = vec2(width.max(avail.x), (y - gap + margin).max(avail.y));
    }

    /// Zoom in or out, keeping `anchor` (content position) in place.
    pub fn zoom_by(&mut self, factor: f32, anchor_screen: Option<Pos2>) {
        let old = self.zoom;
        let new = (old * factor).clamp(0.1, 8.0);
        self.fit = Fit::Custom;
        self.zoom = new;
        // Keep the point under the pointer where it is.
        let k = new / old;
        let a = anchor_screen.map(|p| p - self.viewport.min).unwrap_or(self.viewport.size() / 2.0);
        let cur = self.scroll_offset();
        self.scroll_set = Some(((cur + a) * k - a).max(Vec2::ZERO));
    }

    pub fn scroll_offset(&self) -> Vec2 {
        self.viewport_offset
    }

    /// Which page is at the top third of the view.
    fn page_at_view(&self) -> usize {
        let probe = self.scroll_offset().y + self.viewport.height() * 0.3;
        let mut best = self.page;
        for (i, r) in self.rects.iter().enumerate() {
            if r.is_positive() && r.top() <= probe {
                best = i;
            }
        }
        best
    }

    /// Screen position on a page to display points.
    fn to_disp(&self, page: usize, screen: Pos2, origin: Pos2) -> (f32, f32) {
        let r = self.rects[page].translate(origin.to_vec2());
        ((screen.x - r.left()) / self.zoom, (screen.y - r.top()) / self.zoom)
    }

    fn page_at(&self, screen: Pos2, origin: Pos2, slack: f32) -> Option<usize> {
        self.rects.iter().position(|r| r.is_positive() && r.translate(origin.to_vec2()).expand(slack).contains(screen))
    }

    fn disp_rect_to_screen(&self, page: usize, d: [f32; 4], origin: Pos2) -> Rect {
        let r = self.rects[page].translate(origin.to_vec2());
        Rect::from_min_max(pos2(r.left() + d[0] * self.zoom, r.top() + d[1] * self.zoom), pos2(r.left() + d[2] * self.zoom, r.top() + d[3] * self.zoom))
    }

    pub fn page_rect_to_screen(&self, page: usize, pr: &PdfRect, origin: Pos2) -> Rect {
        let g = self.geom(page);
        self.disp_rect_to_screen(page, g.rect_to_display(pr), origin)
    }

    fn char_at(&self, page: usize, d: (f32, f32), near: f32) -> Option<usize> {
        let data = self.page_data(page)?;
        let g = self.geom(page);
        let mut best: Option<(f32, usize)> = None;
        for (i, c) in data.chars.iter().enumerate() {
            let r = if c.loose.width() > 0.01 { c.loose } else { c.rect };
            if r.width() <= 0.01 {
                continue;
            }
            let b = g.rect_to_display(&r);
            let dx = if d.0 < b[0] { b[0] - d.0 } else if d.0 > b[2] { d.0 - b[2] } else { 0.0 };
            let dy = if d.1 < b[1] { b[1] - d.1 } else if d.1 > b[3] { d.1 - b[3] } else { 0.0 };
            let dist = dx + dy * 3.0;
            if dist <= near && best.map(|(bd, _)| dist < bd).unwrap_or(true) {
                best = Some((dist, i));
            }
        }
        best.map(|(_, i)| i)
    }

    pub fn selected_text(&self) -> Option<String> {
        let s = self.sel?;
        let data = self.page_data(s.page)?;
        let (a, b) = s.range();
        Some(search::text_of(&data.chars, a, b))
    }

    pub fn selection_boxes(&self) -> Option<(usize, Vec<PdfRect>)> {
        let s = self.sel?;
        let data = self.page_data(s.page)?;
        let (a, b) = s.range();
        Some((s.page, search::rects(&data.chars, a, b)))
    }
}

/// Draws one page from the texture cache and lists the tiles it still needs.
#[allow(clippy::too_many_arguments)]
pub fn paint_page(
    ui: &Ui,
    textures: &mut HashMap<TileKey, Tex>,
    frame_no: u64,
    id: DocId,
    page: usize,
    version: u64,
    geom: &PageGeom,
    rect: Rect,
    clip: Rect,
    night: bool,
    want_tiles: bool,
    wanted: &mut Vec<TileKey>,
    previews: &mut Vec<TileKey>,
) {
    let painter = ui.painter_at(clip);
    let ppp = ui.ctx().pixels_per_point();
    let bg = if night { Color32::from_rgb(0x1c, 0x1f, 0x26) } else { Color32::WHITE };
    painter.rect_filled(rect.translate(vec2(0.0, 2.0)), 2, Color32::from_black_alpha(40));
    painter.rect_filled(rect, 0, bg);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let zoom = rect.width() / geom.width.max(1.0);
    // A small whole-page picture first (fast), then sharp tiles.
    let preview_scale = quantize((zoom * ppp).min(260.0 / geom.width.max(geom.height).max(1.0)));
    let preview = TileKey { doc: id, page, version, scale_milli: preview_scale, night, tile: None };
    // Best whole-page picture we have, of any version or size.
    let mut best: Option<(bool, u32, TileKey)> = None;
    for k in textures.keys() {
        if k.doc == id && k.page == page && k.tile.is_none() && k.night == night {
            let cand = (k.version == version, k.scale_milli, *k);
            if best.map(|b| (cand.0, cand.1) > (b.0, b.1)).unwrap_or(true) {
                best = Some(cand);
            }
        }
    }
    if let Some((_, _, k)) = best {
        if let Some(t) = textures.get_mut(&k) {
            t.used = frame_no;
            painter.image(t.handle.id(), rect, uv, Color32::WHITE);
        }
    }
    if !textures.contains_key(&preview) {
        previews.push(preview);
    }
    if !want_tiles {
        return;
    }
    let q = quantize(zoom * ppp);
    let qs = q as f32 / 1000.0;
    // Small pages: the preview is already sharp enough.
    if qs <= preview_scale as f32 / 1000.0 + 0.001 {
        return;
    }
    let full_w = (geom.width * qs).round().max(1.0) as u32;
    let full_h = (geom.height * qs).round().max(1.0) as u32;
    let nx = full_w.div_ceil(TILE);
    let ny = full_h.div_ceil(TILE);
    let px_to_screen = zoom / qs;
    let vis = rect.intersect(clip);
    if !vis.is_positive() {
        return;
    }
    let tx0 = (((vis.left() - rect.left()) / px_to_screen) as u32 / TILE).min(nx - 1);
    let tx1 = (((vis.right() - rect.left()) / px_to_screen) as u32 / TILE).min(nx - 1);
    let ty0 = (((vis.top() - rect.top()) / px_to_screen) as u32 / TILE).min(ny - 1);
    let ty1 = (((vis.bottom() - rect.top()) / px_to_screen) as u32 / TILE).min(ny - 1);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let key = TileKey { doc: id, page, version, scale_milli: q, night, tile: Some((tx, ty)) };
            let x0 = tx * TILE;
            let y0 = ty * TILE;
            let w = TILE.min(full_w - x0);
            let h = TILE.min(full_h - y0);
            let r = Rect::from_min_size(pos2(rect.left() + x0 as f32 * px_to_screen, rect.top() + y0 as f32 * px_to_screen), vec2(w as f32 * px_to_screen, h as f32 * px_to_screen));
            if let Some(t) = textures.get_mut(&key) {
                t.used = frame_no;
                painter.image(t.handle.id(), r, uv, Color32::WHITE);
            } else {
                wanted.push(key);
            }
        }
    }
}

/// A thumbnail of a page, from the cache (or a request for it).
#[allow(clippy::too_many_arguments)]
pub fn paint_thumb(ui: &Ui, textures: &mut HashMap<TileKey, Tex>, frame_no: u64, id: DocId, page: usize, version: u64, geom: &PageGeom, rect: Rect, night: bool, wanted: &mut Vec<TileKey>) {
    let ppp = ui.ctx().pixels_per_point();
    let scale = quantize(rect.width() * ppp / geom.width.max(1.0));
    let key = TileKey { doc: id, page, version, scale_milli: scale, night, tile: None };
    let painter = ui.painter();
    painter.rect_filled(rect.translate(vec2(0.0, 1.5)), 2, Color32::from_black_alpha(40));
    painter.rect_filled(rect, 0, if night { Color32::from_rgb(0x1c, 0x1f, 0x26) } else { Color32::WHITE });
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    if let Some(t) = textures.get_mut(&key) {
        t.used = frame_no;
        painter.image(t.handle.id(), rect, uv, Color32::WHITE);
        return;
    }
    wanted.push(key);
    // Meanwhile, any picture of this page.
    let mut best: Option<TileKey> = None;
    for k in textures.keys() {
        if k.doc == id && k.page == page && k.tile.is_none() && k.night == night && best.map(|b| k.version >= b.version).unwrap_or(true) {
            best = Some(*k);
        }
    }
    if let Some(k) = best {
        if let Some(t) = textures.get_mut(&k) {
            t.used = frame_no;
            painter.image(t.handle.id(), rect, uv, Color32::WHITE);
        }
    }
}

/// The page canvas. Returns what the window should do.
#[allow(clippy::too_many_arguments)]
pub fn canvas(
    ui: &mut Ui,
    d: &mut DocView,
    textures: &mut HashMap<TileKey, Tex>,
    frame_no: u64,
    night: bool,
    wanted: &mut Vec<TileKey>,
    previews: &mut Vec<TileKey>,
    modal: bool,
) -> Vec<Action> {
    let p = pal(ui);
    let mut actions = Vec::new();
    let avail = ui.available_size();
    d.layout(avail);
    // Scroll to a page if asked.
    if let Some((page, y)) = d.pending_scroll.take() {
        if let Some(r) = d.rects.get(page) {
            if r.is_positive() {
                d.scroll_set = Some(vec2(d.viewport_offset.x, (r.top() - 12.0 + y * d.zoom).max(0.0)));
            }
        }
    }
    let mut area = egui::ScrollArea::both().auto_shrink([false, false]).id_salt(("canvas", d.id));
    if let Some(off) = d.scroll_set.take() {
        area = area.scroll_offset(off);
    }
    let space_down = ui.input(|i| i.key_down(egui::Key::Space)) && !ui.ctx().wants_keyboard_input();
    let panning = d.tool == Tool::Hand || space_down || matches!(d.drag, Some(Drag::Pan));
    // Dragging is handled by the tools, not by the scroll area.
    area = area.drag_to_scroll(false);
    let out = area.show_viewport(ui, |ui, viewport| {
        ui.set_min_size(d.content);
        let origin = ui.min_rect().min;
        d.viewport = Rect::from_min_size(origin + viewport.min.to_vec2(), viewport.size());
        d.viewport_offset = viewport.min.to_vec2();
        let clip = ui.clip_rect();
        let (resp_rect, resp) = ui.allocate_exact_size(d.content, Sense::click_and_drag());
        let _ = resp_rect;
        let painter = ui.painter_at(clip);
        // Pages.
        let n = d.page_count();
        let screen_view = Rect::from_min_size(origin + viewport.min.to_vec2(), viewport.size());
        for i in 0..n {
            let r = d.rects[i];
            if !r.is_positive() {
                continue;
            }
            let sr = r.translate(origin.to_vec2());
            if !sr.intersects(screen_view.expand(200.0)) {
                continue;
            }
            let visible = sr.intersects(screen_view);
            paint_page(ui, textures, frame_no, d.id, i, d.version(i), &d.sum.pages[i], sr, clip, night, visible, wanted, previews);
            if visible && d.page_data(i).is_none_or(|x| x.light) && !d.data_asked.contains(&(i, d.version(i))) {
                d.data_asked.insert((i, d.version(i)));
                actions.push(Action::NeedData(i));
            }
            // Overlays: search hits, selection, redaction marks, fields, comments.
            if let Some(data) = d.page_data(i).cloned() {
                for (k, (hp, a, b)) in d.search.hits.iter().enumerate() {
                    if *hp != i {
                        continue;
                    }
                    let cur = k == d.search.current;
                    for pr in search::rects(&data.chars, *a, *b) {
                        let s = d.page_rect_to_screen(i, &pr, origin);
                        let c = if cur { Color32::from_rgba_unmultiplied(255, 140, 0, 110) } else { Color32::from_rgba_unmultiplied(255, 214, 0, 90) };
                        painter.rect_filled(s.expand(1.0), 2, c);
                    }
                }
                if let Some(sel) = d.sel.filter(|s| s.page == i) {
                    let (a, b) = sel.range();
                    for pr in search::rects(&data.chars, a, b) {
                        let s = d.page_rect_to_screen(i, &pr, origin);
                        painter.rect_filled(s, 0, Color32::from_rgba_unmultiplied(40, 110, 255, 70));
                    }
                }
                if !data.fields.is_empty() && d.tool == Tool::Select {
                    let hover = ui.input(|inp| inp.pointer.hover_pos());
                    for f in &data.fields {
                        let s = d.page_rect_to_screen(i, &f.rect, origin);
                        if hover.map(|h| s.contains(h)).unwrap_or(false) && !f.read_only {
                            painter.rect_stroke(s, 2, Stroke::new(1.5_f32, p.accent), StrokeKind::Outside);
                            ui.ctx().set_cursor_icon(match f.kind {
                                crate::pdfium::FieldKind::Text => egui::CursorIcon::Text,
                                _ => egui::CursorIcon::PointingHand,
                            });
                        }
                    }
                }
                if d.tool == Tool::Select {
                    let hover = ui.input(|inp| inp.pointer.hover_pos());
                    for l in &data.links {
                        let s = d.page_rect_to_screen(i, &l.rect, origin);
                        if hover.map(|h| s.contains(h)).unwrap_or(false) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            painter.rect_stroke(s, 2, Stroke::new(1.0_f32, p.info.gamma_multiply(0.6)), StrokeKind::Outside);
                        }
                    }
                }
                if let Some((sp, si)) = d.annot_sel {
                    if sp == i {
                        if let Some(a) = data.annots.iter().find(|a| a.index == si) {
                            let mut s = d.page_rect_to_screen(i, &a.rect, origin);
                            if let Some(Drag::MoveAnnot { page, from, to, .. }) = &d.drag {
                                if *page == i {
                                    s = s.translate(vec2((to.0 - from.0) * d.zoom, (to.1 - from.1) * d.zoom));
                                }
                            }
                            painter.rect_stroke(s.expand(3.0), 3, Stroke::new(1.5_f32, p.accent), StrokeKind::Outside);
                        }
                    }
                }
            }
            for (mp, mr) in &d.marks {
                if *mp == i {
                    let s = d.page_rect_to_screen(i, mr, origin);
                    painter.rect(s, 0, Color32::from_rgba_unmultiplied(220, 30, 40, 60), Stroke::new(1.5_f32, Color32::from_rgb(220, 30, 40)), StrokeKind::Inside);
                }
            }
        }

        // Drag previews.
        match &d.drag {
            Some(Drag::Area { page, from, to, text: None }) => {
                let r = d.rects[*page].translate(origin.to_vec2());
                let a = pos2(r.left() + from.0 * d.zoom, r.top() + from.1 * d.zoom);
                let b = pos2(r.left() + to.0 * d.zoom, r.top() + to.1 * d.zoom);
                let rr = Rect::from_two_pos(a, b);
                let color = match d.tool {
                    Tool::Redact => Color32::from_rgb(220, 30, 40),
                    _ => p.accent,
                };
                match d.tool {
                    Tool::Ellipse => {
                        painter.add(egui::Shape::ellipse_stroke(rr.center(), rr.size() / 2.0, Stroke::new(1.5_f32, color)));
                    }
                    Tool::Line | Tool::Arrow => {
                        painter.line_segment([a, b], Stroke::new(2.0_f32, color));
                    }
                    Tool::WhiteOut => {
                        painter.rect(rr, 0, Color32::from_white_alpha(230), Stroke::new(1.0_f32, color), StrokeKind::Inside);
                    }
                    _ => {
                        painter.rect(rr, 0, color.gamma_multiply(0.12), Stroke::new(1.5_f32, color), StrokeKind::Inside);
                    }
                }
            }
            Some(Drag::Ink { page, points }) => {
                let r = d.rects[*page].translate(origin.to_vec2());
                let pts: Vec<Pos2> = points.iter().map(|(u, v)| pos2(r.left() + u * d.zoom, r.top() + v * d.zoom)).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(2.0_f32 * d.zoom.max(0.5), p.accent)));
            }
            _ => {}
        }

        // Pointer handling.
        if modal {
            return;
        }
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        if panning {
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            if resp.dragged() {
                let delta = resp.drag_delta();
                d.scroll_set = Some((d.viewport_offset - delta).max(Vec2::ZERO));
                d.drag = Some(Drag::Pan);
            }
            if resp.drag_stopped() {
                d.drag = None;
            }
            return;
        }
        if d.tool == Tool::Select || d.tool.is_markup() || d.tool == Tool::Redact {
            if let Some(pp) = resp.hover_pos() {
                if let Some(page) = d.page_at(pp, origin, 0.0) {
                    let dp = d.to_disp(page, pp, origin);
                    if d.char_at(page, dp, 1.0).is_some() && d.drag.is_none() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                    }
                }
            }
        } else if d.tool != Tool::Organise {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }

        if resp.drag_started() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if let Some(page) = d.page_at(pp, origin, 0.0) {
                    let dp = d.to_disp(page, pp, origin);
                    let g = d.geom(page);
                    match d.tool {
                        Tool::Select => {
                            // Dragging a selected comment moves it.
                            let pt = g.to_page(dp.0, dp.1);
                            let hit_annot = d.annot_sel.filter(|(sp, _)| *sp == page).and_then(|(_, si)| {
                                d.page_data(page).and_then(|data| data.annots.iter().find(|a| a.index == si && a.movable && a.rect.contains_point(pt.0, pt.1)).map(|a| a.index))
                            });
                            if let Some(index) = hit_annot {
                                d.drag = Some(Drag::MoveAnnot { page, index, from: dp, to: dp });
                            } else if let Some(c) = d.char_at(page, dp, 4.0) {
                                d.drag = Some(Drag::Select { page, start: c });
                                d.sel = Some(TextSel { page, a: c, b: c });
                            } else {
                                d.drag = Some(Drag::Pan);
                            }
                        }
                        Tool::Highlight | Tool::Underline | Tool::Strike | Tool::Redact => {
                            if let Some(c) = d.char_at(page, dp, 2.0) {
                                d.drag = Some(Drag::Area { page, from: dp, to: dp, text: Some(c) });
                                d.sel = Some(TextSel { page, a: c, b: c });
                            } else {
                                d.drag = Some(Drag::Area { page, from: dp, to: dp, text: None });
                            }
                        }
                        Tool::Pen => d.drag = Some(Drag::Ink { page, points: vec![dp] }),
                        t if t.drags_area() => d.drag = Some(Drag::Area { page, from: dp, to: dp, text: None }),
                        _ => {}
                    }
                }
            }
        }
        if resp.dragged() {
            if let Some(pp) = pointer {
                match &mut d.drag {
                    Some(Drag::Pan) => {
                        let delta = resp.drag_delta();
                        let off = d.viewport_offset;
                        d.scroll_set = Some((off - delta).max(Vec2::ZERO));
                    }
                    Some(Drag::Select { page, start }) => {
                        let (page, start) = (*page, *start);
                        let dp = d.to_disp(page, pp, origin);
                        if let Some(c) = d.char_at(page, dp, 60.0) {
                            d.sel = Some(TextSel { page, a: start, b: c });
                        }
                    }
                    Some(Drag::Area { page, text: Some(start), .. }) => {
                        let (page, start) = (*page, *start);
                        let dp = d.to_disp(page, pp, origin);
                        if let Some(c) = d.char_at(page, dp, 60.0) {
                            d.sel = Some(TextSel { page, a: start, b: c });
                        }
                    }
                    Some(Drag::Area { page, to, .. }) | Some(Drag::MoveAnnot { page, to, .. }) => {
                        let page = *page;
                        let r = d.rects[page].translate(origin.to_vec2());
                        let g = d.sum.pages[page];
                        *to = (((pp.x - r.left()) / d.zoom).clamp(0.0, g.width), ((pp.y - r.top()) / d.zoom).clamp(0.0, g.height));
                    }
                    Some(Drag::Ink { page, points }) => {
                        let page = *page;
                        let r = d.rects[page].translate(origin.to_vec2());
                        let g = d.sum.pages[page];
                        let q = (((pp.x - r.left()) / d.zoom).clamp(0.0, g.width), ((pp.y - r.top()) / d.zoom).clamp(0.0, g.height));
                        if points.last().map(|l| (l.0 - q.0).abs() + (l.1 - q.1).abs() > 0.8).unwrap_or(true) {
                            points.push(q);
                        }
                    }
                    None => {}
                }
            }
            // Scroll when dragging near the edges.
            if let (Some(pp), true) = (pointer, !matches!(d.drag, Some(Drag::Pan) | None)) {
                let v = screen_view;
                let mut dy = 0.0;
                if pp.y > v.bottom() - 24.0 {
                    dy = 12.0;
                } else if pp.y < v.top() + 24.0 {
                    dy = -12.0;
                }
                if dy != 0.0 {
                    d.scroll_set = Some((d.viewport_offset + vec2(0.0, dy)).max(Vec2::ZERO));
                    ui.ctx().request_repaint();
                }
            }
        }
        if resp.drag_stopped() {
            match d.drag.take() {
                Some(Drag::Area { page, text: Some(_), from, to }) => {
                    if let Some((sp, boxes)) = d.selection_boxes() {
                        if d.tool == Tool::Redact {
                            for b in boxes {
                                d.marks.push((sp, b));
                            }
                        } else {
                            actions.push(Action::Markup { page: sp, tool: d.tool, boxes });
                        }
                        d.sel = None;
                    } else {
                        let _ = (page, from, to);
                    }
                }
                Some(Drag::Area { page, from, to, text: None }) => {
                    let g = d.geom(page);
                    let area = g.rect_to_page([from.0.min(to.0), from.1.min(to.1), from.0.max(to.0), from.1.max(to.1)]);
                    let big = (from.0 - to.0).abs() > 3.0 && (from.1 - to.1).abs() > 3.0;
                    let pf = g.to_page(from.0, from.1);
                    let pt = g.to_page(to.0, to.1);
                    match d.tool {
                        Tool::Redact if big => d.marks.push((page, area)),
                        t if t.is_markup() && big => actions.push(Action::Markup { page, tool: t, boxes: vec![area] }),
                        Tool::Rect | Tool::Ellipse | Tool::Line | Tool::Arrow => actions.push(Action::Shape { page, tool: d.tool, from: pf, to: pt }),
                        Tool::AddImage if big => actions.push(Action::AddImage { page, area }),
                        Tool::WhiteOut if big => actions.push(Action::WhiteOut { page, area }),
                        Tool::Crop if big => actions.push(Action::Crop { page, area }),
                        Tool::Signature => actions.push(Action::Signature { page, area, click: !big }),
                        _ => {}
                    }
                }
                Some(Drag::Ink { page, points }) => {
                    let g = d.geom(page);
                    let pts: Vec<(f32, f32)> = points.iter().map(|&(u, v)| g.to_page(u, v)).collect();
                    if pts.len() > 1 {
                        actions.push(Action::Ink { page, points: pts });
                    }
                }
                Some(Drag::MoveAnnot { page, index, from, to }) => {
                    let g = d.geom(page);
                    let a = g.to_page(from.0, from.1);
                    let b = g.to_page(to.0, to.1);
                    if (a.0 - b.0).abs() + (a.1 - b.1).abs() > 0.5 {
                        actions.push(Action::MoveAnnot { page, index, dx: b.0 - a.0, dy: b.1 - a.1 });
                    }
                }
                _ => {}
            }
        }
        if resp.clicked() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if let Some(page) = d.page_at(pp, origin, 0.0) {
                    let dp = d.to_disp(page, pp, origin);
                    let g = d.geom(page);
                    let pt = g.to_page(dp.0, dp.1);
                    d.page = page;
                    match d.tool {
                        Tool::Select => {
                            d.sel = None;
                            let data = d.page_data(page).cloned();
                            let mut handled = false;
                            if let Some(data) = data {
                                if let Some(f) = data.fields.iter().find(|f| f.rect.contains_point(pt.0, pt.1) && !f.read_only) {
                                    actions.push(Action::FieldClick { page, field: f.clone() });
                                    handled = true;
                                }
                                if !handled {
                                    if let Some(l) = data.links.iter().find(|l| l.rect.contains_point(pt.0, pt.1)) {
                                        actions.push(Action::Link(l.target.clone()));
                                        handled = true;
                                    }
                                }
                                if !handled {
                                    let hit = data.annots.iter().rev().find(|a| a.rect.contains_point(pt.0, pt.1) && a.kind != "Link" && a.kind != "Widget" && a.kind != "Popup");
                                    d.annot_sel = hit.map(|a| (page, a.index));
                                    if let Some(a) = hit {
                                        if resp.double_clicked() || a.kind == "Note" {
                                            actions.push(Action::EditAnnot { page, index: a.index });
                                        }
                                    }
                                }
                            }
                        }
                        Tool::Note => actions.push(Action::Note { page, at: pt }),
                        Tool::TextBox => actions.push(Action::TextBox { page, at: pt }),
                        Tool::Stamp => actions.push(Action::Stamp { page, at: pt }),
                        Tool::AddText => actions.push(Action::AddText { page, at: pt }),
                        Tool::Signature => {
                            let area = PdfRect::new(pt.0, pt.1, pt.0, pt.1);
                            actions.push(Action::Signature { page, area, click: true });
                        }
                        _ => {}
                    }
                }
            }
        }
        // Ctrl + wheel zooms around the pointer.
        let (zoom_delta, hover) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
        if (zoom_delta - 1.0).abs() > 0.001 && hover.map(|h| screen_view.contains(h)).unwrap_or(false) {
            d.zoom_by(zoom_delta, hover);
        }
    });
    let _ = out;
    if !d.continuous {
        // Wheel at the ends of a page turns it.
    } else if d.drag.is_none() {
        let cur = d.page_at_view();
        d.page = cur;
    }
    actions
}

pub fn outline_key(path: &[usize]) -> String {
    path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_in_a_form_survives_news_about_other_changes() {
        let g = PageGeom { width: 612.0, height: 792.0, rotation: 0, bbox: PdfRect::new(0.0, 0.0, 612.0, 792.0) };
        let sum = Summary { id: 1, pages: vec![g; 2], page_versions: vec![1, 1], ..Default::default() };
        let mut d = DocView::new(sum.clone(), &Settings::default());
        let fe = || FieldEdit { page: 0, annot: 1, name: "notes".into(), text: "half a sen".into(), before: String::new(), rect: g.bbox, multiline: true, focus: false };
        d.field_edit = Some(fe());
        d.pending = 1;
        d.set_summary(Summary { page_versions: vec![2, 1], ..sum.clone() });
        assert_eq!(d.field_edit.as_ref().unwrap().text, "half a sen");
        // A change is still on its way: closing now has to ask.
        assert!(d.sum.dirty);
        d.set_tool(Tool::Highlight);
        assert!(d.field_edit.is_some(), "the window commits it, set_tool must not drop it");
        d.pending = 0;
        d.set_summary(Summary { pages: vec![g], page_versions: vec![3], ..sum });
        assert!(d.field_edit.is_none() && !d.sum.dirty);
    }
}
