//! Settings, saved as JSON in `%LOCALAPPDATA%\PDFKitForge\settings.json`.
//! Recent files and saved signatures live in the same file.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

/// How a new document is sized in the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum ZoomMode {
    #[default]
    FitWidth,
    FitPage,
    Actual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Recent {
    pub path: PathBuf,
    /// The page that was open (0-based).
    pub page: usize,
    pub pages: usize,
}

/// A saved signature: pen strokes in a 0..1 box (y down) with its aspect, or
/// typed text in a handwriting style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SavedSignature {
    pub name: String,
    pub strokes: Vec<Vec<(f32, f32)>>,
    /// width / height of the drawing box.
    pub aspect: f32,
    pub text: String,
    /// 0 = first handwriting font, 1 = second.
    pub text_style: u8,
    pub color: [u8; 3],
    /// A picture (PNG) stored next to the settings.
    pub image: Option<PathBuf>,
}

pub const MAX_RECENT: usize = 15;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub zoom_mode: ZoomMode,
    /// Pages one below the other (otherwise one page at a time).
    pub continuous: bool,
    pub two_pages: bool,
    /// Dark pages (colours inverted) in the viewer.
    pub night: bool,
    pub show_sidebar: bool,
    pub recent: Vec<Recent>,
    /// Name written into notes and comments.
    pub author: String,
    pub signatures: Vec<SavedSignature>,
    pub image_dpi: u32,
    pub jpeg_quality: u8,
    pub ocr_language: String,
    pub last_folder: Option<PathBuf>,
    /// Remember the page of recently opened files.
    pub remember_page: bool,
    /// Highlight colour for new markup.
    pub highlight: [u8; 3],
    pub pen: [u8; 3],
    pub pen_width: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            theme: ThemeChoice::System,
            zoom_mode: ZoomMode::FitWidth,
            continuous: true,
            two_pages: false,
            night: false,
            show_sidebar: true,
            recent: Vec::new(),
            author: std::env::var("USERNAME").unwrap_or_default(),
            signatures: Vec::new(),
            image_dpi: 150,
            jpeg_quality: 85,
            ocr_language: String::new(),
            last_folder: None,
            remember_page: true,
            highlight: [255, 214, 0],
            pen: [230, 57, 70],
            pen_width: 2.0,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let file = dir.join("settings.json");
        let Ok(bytes) = std::fs::read(&file) else { return Settings::default() };
        match serde_json::from_slice(&bytes) {
            Ok(s) => s,
            Err(_) => {
                // Saved signatures live in here: keep the file for repair
                // instead of writing over it.
                let _ = std::fs::copy(&file, dir.join("settings.json.damaged"));
                Settings::default()
            }
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = dir.join("settings.json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dir.join("settings.json")).map_err(|e| e.to_string())
    }

    /// Puts a file at the top of the recent list, keeping the page it was
    /// left at.
    pub fn opened(&mut self, path: &Path, pages: usize) {
        let page = self.page_of(path).unwrap_or(0);
        self.touch_recent(path, page, pages);
    }

    fn page_of(&self, path: &Path) -> Option<usize> {
        let key = path.to_string_lossy().to_lowercase();
        self.recent.iter().find(|r| r.path.to_string_lossy().to_lowercase() == key).map(|r| r.page)
    }

    /// Puts a file at the top of the recent list.
    pub fn touch_recent(&mut self, path: &Path, page: usize, pages: usize) {
        let key = path.to_string_lossy().to_lowercase();
        self.recent.retain(|r| r.path.to_string_lossy().to_lowercase() != key);
        self.recent.insert(0, Recent { path: path.to_path_buf(), page, pages });
        self.recent.truncate(MAX_RECENT);
    }

    pub fn recent_page(&self, path: &Path) -> Option<usize> {
        if !self.remember_page {
            return None;
        }
        self.page_of(path)
    }
}

/// `%LOCALAPPDATA%\PDFKitForge` (or `PDFKITFORGE_DATA`).
pub fn app_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PDFKITFORGE_DATA").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PDFKitForge")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_recent_and_defaults() {
        let dir = std::env::temp_dir().join(format!("pdfkitforge-settings-{}", std::process::id()));
        let mut s = Settings::default();
        for i in 0..20 {
            s.touch_recent(Path::new(&format!("D:\\docs\\{i}.pdf")), i, 10);
        }
        s.touch_recent(Path::new("D:\\DOCS\\5.pdf"), 3, 10);
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0].page, 3);
        assert_eq!(s.recent_page(Path::new("d:\\docs\\5.pdf")), Some(3));
        // Opening it again must not forget the page.
        s.opened(Path::new("D:\\docs\\5.pdf"), 10);
        assert_eq!(s.recent_page(Path::new("D:\\docs\\5.pdf")), Some(3));
        s.signatures.push(SavedSignature { name: "Mine".into(), strokes: vec![vec![(0.1, 0.2), (0.5, 0.6)]], aspect: 3.0, ..Default::default() });
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        std::fs::write(dir.join("settings.json"), "{\"night\":true,\"zzz\":1}").unwrap();
        let partial = Settings::load(&dir);
        assert!(partial.night);
        assert!(partial.continuous);
        assert!(!dir.join("settings.json.damaged").exists());
        // A damaged file is kept, not silently lost with the next save.
        std::fs::write(dir.join("settings.json"), "{\"signatures\":[{\"name\":\"Mi").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        Settings::default().save(&dir).unwrap();
        assert!(std::fs::read_to_string(dir.join("settings.json.damaged")).unwrap().contains("signatures"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
