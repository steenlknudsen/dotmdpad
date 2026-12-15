//! The open document: its text, where it lives, and whether it has unsaved changes.

use std::path::PathBuf;

pub const UNTITLED: &str = "Untitled.md";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub words: usize,
    pub chars: usize,
    pub lines: usize,
}

impl Stats {
    pub fn of(text: &str) -> Self {
        Self {
            words: text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count(),
            chars: text.chars().count(),
            lines: if text.is_empty() { 1 } else { text.lines().count() + usize::from(text.ends_with('\n')) },
        }
    }

    /// Estimated reading time in minutes (at ~230 words per minute), at least 1.
    pub fn reading_minutes(&self) -> usize {
        self.words.div_ceil(230).max(1)
    }
}

pub struct Document {
    pub text: String,
    /// The file on disk (native only). `None` for new or web documents.
    pub path: Option<PathBuf>,
    /// File name shown in the title bar.
    pub name: String,
    /// Increments on every change; used to invalidate caches.
    pub revision: u64,
    /// The file used Windows (CRLF) line endings; they are restored when saving.
    pub crlf: bool,
    saved_text: String,
    dirty: bool,
}

impl Default for Document {
    fn default() -> Self {
        Self::new_untitled(String::new())
    }
}

impl Document {
    pub fn new_untitled(text: String) -> Self {
        Self {
            saved_text: text.clone(),
            text,
            path: None,
            name: UNTITLED.to_owned(),
            revision: 0,
            crlf: false,
            dirty: false,
        }
    }

    /// Create a document from raw file contents (see [`decode_text`]).
    pub fn from_bytes(name: String, path: Option<PathBuf>, bytes: &[u8]) -> Self {
        let (text, crlf) = normalize_newlines(decode_text(bytes));
        Self { crlf, ..Self::from_file(name, path, text) }
    }

    pub fn from_file(name: String, path: Option<PathBuf>, text: String) -> Self {
        Self { name, path, ..Self::new_untitled(text) }
    }

    /// The text as it should be written to disk (restoring CRLF line endings if needed).
    pub fn contents_for_saving(&self) -> String {
        if self.crlf { self.text.replace('\n', "\r\n") } else { self.text.clone() }
    }

    /// Call after `text` was modified.
    pub fn mark_changed(&mut self) {
        self.revision += 1;
        self.dirty = self.text != self.saved_text;
    }

    /// Call after the document was successfully written somewhere.
    pub fn mark_saved(&mut self) {
        self.saved_text.clone_from(&self.text);
        self.dirty = false;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The text as it was last saved (or loaded).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))] // the web version doesn't watch files
    pub fn saved_text(&self) -> &str {
        &self.saved_text
    }

    /// The file on disk now holds `text` (e.g. changed by another program, or deleted when
    /// `text` is empty). The document is unsaved if it differs.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn set_saved_text(&mut self, text: String) {
        self.saved_text = text;
        self.dirty = self.text != self.saved_text;
    }

    /// A name without the extension, used as the default title for exports.
    pub fn stem(&self) -> &str {
        self.name.rsplit_once('.').map_or(self.name.as_str(), |(stem, _)| stem)
    }
}

/// Decode file bytes as text: strips a UTF-8 BOM, decodes UTF-16 with BOM,
/// and falls back to lossy UTF-8 for anything else.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| -> String {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Convert CRLF line endings to LF so the editor and cursor math stay simple.
/// Returns the text and whether CRLF was found.
pub fn normalize_newlines(text: String) -> (String, bool) {
    if text.contains("\r\n") { (text.replace("\r\n", "\n"), true) } else { (text, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_changed_or_deleted_elsewhere() {
        let mut doc = Document::from_file("a.md".into(), None, "hello".into());
        // Another program wrote something else: our text is now unsaved.
        doc.set_saved_text("hello from elsewhere".into());
        assert!(doc.is_dirty());
        assert_eq!(doc.saved_text(), "hello from elsewhere");
        // The file was deleted: an empty document needs no saving, a non-empty one does.
        doc.set_saved_text(String::new());
        assert!(doc.is_dirty());
        let mut empty = Document::from_file("b.md".into(), None, String::new());
        empty.set_saved_text(String::new());
        assert!(!empty.is_dirty());
    }

    #[test]
    fn dirty_tracks_real_changes() {
        let mut d = Document::new_untitled("abc".into());
        assert!(!d.is_dirty());
        d.text.push('d');
        d.mark_changed();
        assert!(d.is_dirty());
        d.text.pop();
        d.mark_changed();
        assert!(!d.is_dirty(), "undoing back to the saved text is not dirty");
        d.text.push('!');
        d.mark_changed();
        d.mark_saved();
        assert!(!d.is_dirty());
    }

    #[test]
    fn stats() {
        let s = Stats::of("Hello, world!\n\n- item two\n");
        assert_eq!(s.words, 4);
        assert_eq!(s.lines, 4);
        assert_eq!(Stats::of("").lines, 1);
        assert_eq!(Stats { words: 231, chars: 0, lines: 0 }.reading_minutes(), 2);
    }

    #[test]
    fn decodes_boms_and_newlines() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFhi"), "hi");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(normalize_newlines("a\r\nb".into()), ("a\nb".into(), true));
    }

    #[test]
    fn crlf_round_trip() {
        let d = Document::from_bytes("a.md".into(), None, b"one\r\ntwo\r\n");
        assert_eq!(d.text, "one\ntwo\n");
        assert_eq!(d.contents_for_saving(), "one\r\ntwo\r\n");
        assert!(!d.is_dirty());
    }

    #[test]
    fn stem() {
        assert_eq!(Document::from_file("notes.md".into(), None, String::new()).stem(), "notes");
        assert_eq!(Document::from_file("README".into(), None, String::new()).stem(), "README");
    }
}
