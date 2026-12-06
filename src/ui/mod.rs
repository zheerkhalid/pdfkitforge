//! The egui user interface: home, the document viewer with its tools,
//! merge, batch, compare and settings.

mod app;
mod bidi;
mod dialogs;
mod doc;
mod pages;
mod theme;
pub mod viewer;
mod widgets;

use eframe::egui;
use std::path::PathBuf;

/// How the window was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Open invented documents; nothing on this PC is read or changed.
    pub demo: bool,
    /// Render the chosen view to this PNG (1280 x 800), then exit.
    pub screenshot: Option<PathBuf>,
    /// Which view to open first (for screenshots): `home`, `viewer`,
    /// `annotate`, `organise`, `kurdish`, `forms`, `sign`, `redact`,
    /// `merge`, `batch`, `compare`, `settings`, `compress`, `watermark`,
    /// `security`, `about`, `night`, `search`.
    pub view: Option<String>,
    /// Force the light theme (for screenshots).
    pub light: bool,
    /// Files to open at start.
    pub files: Vec<PathBuf>,
    /// Put `files` into the merge list instead of opening them.
    pub merge: bool,
}

/// Starts the window.
pub fn run(options: Options, icon: egui::IconData) -> eframe::Result<()> {
    app::run(options, icon)
}
