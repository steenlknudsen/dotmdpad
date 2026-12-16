//! User preferences that persist between sessions.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    Editor,
    Split,
    Preview,
}

impl ViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Editor => "Edit",
            Self::Split => "Split",
            Self::Preview => "Preview",
        }
    }

    pub fn shows_editor(self) -> bool {
        self != Self::Preview
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Follow system",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// Paper size used for PDF and OpenDocument export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaperSize {
    A4,
    Letter,
}

impl PaperSize {
    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4 (210 × 297 mm)",
            Self::Letter => "US Letter (8.5 × 11 in)",
        }
    }

    /// Width and height in centimetres.
    pub fn size_cm(self) -> (f32, f32) {
        match self {
            Self::A4 => (21.0, 29.7),
            Self::Letter => (21.59, 27.94),
        }
    }

    /// The CSS `@page { size: … }` value.
    pub fn css(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "letter",
        }
    }
}

/// An unsaved document kept in browser storage so a page reload doesn't lose work.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Draft {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub view_mode: ViewMode,
    pub theme: ThemeChoice,
    pub editor_font_size: f32,
    pub show_outline: bool,
    pub sync_scroll: bool,
    pub smart_lists: bool,
    /// Turn pasted plain text into Markdown automatically.
    pub autoformat_paste: bool,
    /// Paste content from web pages and Word as Markdown, keeping its formatting (desktop).
    pub paste_rich: bool,
    /// Save changes to the file automatically (desktop, documents that have a file).
    /// (Named `auto_save` because an earlier `autosave` setting was off by default.)
    pub auto_save: bool,
    /// Windows: the one-time tip about installing has been shown.
    pub install_offered: bool,
    /// Desktop: files open in tabs, reopened on the next start.
    pub open_files: Vec<std::path::PathBuf>,
    /// Desktop: which of `open_files` was the active tab.
    pub active_file: usize,
    /// Desktop: the folder shown in the sidebar.
    pub folder: Option<std::path::PathBuf>,
    /// Desktop: the folder sidebar is visible.
    pub show_folder: bool,
    /// Underline misspelled words in the editor (desktop).
    pub spell_check: bool,
    /// Dictionaries to check with (`en_US`, `da_DK`); `None`: English plus the system's language.
    pub spell_languages: Option<Vec<String>>,
    /// Words added to the dictionary.
    pub personal_words: Vec<String>,
    /// Tighter UI with menus folded into a ☰ button and no native title bar on desktop.
    pub compact_ui: bool,
    /// Keep text in a narrow, centered column on wide screens (otherwise full width).
    pub limit_line_width: bool,
    pub paper: PaperSize,
    pub recent_files: Vec<std::path::PathBuf>,
    pub seen_welcome: bool,
    /// Web only: the document being edited (older versions had a single document).
    pub draft: Option<Draft>,
    /// Web only: the documents open in tabs.
    pub drafts: Vec<Draft>,
    /// Web only: the active tab.
    pub active_draft: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Split,
            theme: ThemeChoice::System,
            editor_font_size: 15.0,
            show_outline: false,
            sync_scroll: true,
            smart_lists: true,
            autoformat_paste: true,
            paste_rich: true,
            auto_save: true,
            install_offered: false,
            open_files: Vec::new(),
            active_file: 0,
            folder: None,
            show_folder: true,
            spell_check: true,
            spell_languages: None,
            personal_words: Vec::new(),
            compact_ui: true,
            limit_line_width: false,
            paper: PaperSize::A4,
            recent_files: Vec::new(),
            seen_welcome: false,
            draft: None,
            drafts: Vec::new(),
            active_draft: 0,
        }
    }
}

pub const MAX_RECENT: usize = 10;
pub const MIN_FONT: f32 = 9.0;
pub const MAX_FONT: f32 = 32.0;

impl Settings {
    pub const STORAGE_KEY: &'static str = "dotmdpad_settings";

    pub fn add_recent(&mut self, path: std::path::PathBuf) {
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_dedupe_and_cap() {
        let mut s = Settings::default();
        for i in 0..15 {
            s.add_recent(format!("{i}.md").into());
        }
        s.add_recent("12.md".into());
        assert_eq!(s.recent_files.len(), MAX_RECENT);
        assert_eq!(s.recent_files[0], std::path::PathBuf::from("12.md"));
        assert_eq!(s.recent_files.iter().filter(|p| p.ends_with("12.md")).count(), 1);
    }

    #[test]
    fn older_settings_deserialize_with_defaults() {
        // eframe stores settings as RON. Fields added in later versions must fall
        // back to their defaults (thanks to #[serde(default)]).
        let s: Settings = ron::from_str("(editor_font_size: 18.0)").expect("valid ron");
        assert_eq!(s.editor_font_size, 18.0);
        assert_eq!(s.view_mode, ViewMode::Split);
        assert!(s.smart_lists);
        assert!(s.compact_ui, "compact mode is the default");
        assert!(s.auto_save, "auto-save is on by default");
        assert!(!s.limit_line_width, "text uses the full width by default");
        assert!(s.spell_check && s.spell_languages.is_none() && s.folder.is_none());
        // The first version of auto-save was off by default; that stored value is ignored.
        let s: Settings = ron::from_str("(autosave: false)").expect("valid ron");
        assert!(s.auto_save);
    }
}
