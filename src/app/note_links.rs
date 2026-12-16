//! Links between notes (desktop): type `[[` to link to another note, Ctrl+click a link (or
//! click it in the preview) to open it, see which notes link here, and keep links working
//! when a note is renamed.

use std::path::{Path, PathBuf};

use egui::text::CCursor;
use egui::{Align, Id, Key, Layout, Modifiers, RichText, Ui};

use super::{DotMdPadApp, dialog_frame};
use crate::links;

/// The "link to a note" list that `[[` opens in the editor.
#[derive(Default)]
pub(super) struct LinkPicker {
    /// Character index of the `[[`.
    start: usize,
    selected: usize,
    /// (label, file) for `for_query`.
    matches: Vec<(String, PathBuf)>,
    for_query: Option<String>,
}

impl DotMdPadApp {
    /// Notes that can be linked to: the folder's documents (or those next to this note), not
    /// this note itself. Labels are paths relative to the folder.
    fn link_candidates(&self) -> Vec<(String, PathBuf)> {
        let this = self.doc.path.clone();
        let not_this = |p: &PathBuf| this.as_ref().is_none_or(|t| !links::same_file(t, p));
        if let Some(folder) = &self.folders.folder {
            return folder.files.iter().filter(|p| not_this(p)).map(|p| (folder.relative(p), p.clone())).collect();
        }
        let Some(dir) = self.doc_dir() else { return Vec::new() };
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| crate::workspace::is_document(p)).collect())
            .unwrap_or_default();
        files.sort();
        files.into_iter().filter(not_this).map(|p| (super::file_name_of(&p), p)).collect()
    }

    /// Before the editor handles keys: the open `[[` list takes the arrow keys, Enter, Tab and
    /// Escape. Closes the list when the cursor left the `[[…` being typed.
    pub(super) fn link_picker_keys(&mut self, ctx: &egui::Context) {
        if self.showing_other {
            return; // the list belongs to the document being worked on
        }
        let Some(picker) = &self.link_picker else { return };
        let cursor = self.current_selection(ctx).end;
        let chars: Vec<char> = self.doc.text.chars().collect();
        let still_typing = cursor >= picker.start + 2
            && chars.get(picker.start..picker.start + 2) == Some(&['[', '['][..])
            && chars[picker.start + 2..cursor].iter().all(|&c| c != '\n' && c != ']');
        if !still_typing || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.link_picker = None;
            return;
        }
        let query: String = chars[picker.start + 2..cursor].iter().collect();
        if picker.for_query.as_deref() != Some(query.as_str()) {
            let candidates = self.link_candidates();
            let matches = crate::workspace::best_matches(&query, &candidates, 8).into_iter().cloned().collect();
            let picker = self.link_picker.as_mut().expect("checked");
            picker.matches = matches;
            picker.for_query = Some(query);
            picker.selected = 0;
        }
        let picker = self.link_picker.as_mut().expect("checked");
        let count = picker.matches.len();
        if count == 0 {
            return;
        }
        let (up, down, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Tab),
            )
        });
        if up {
            picker.selected = (picker.selected + count - 1) % count;
        }
        if down {
            picker.selected = (picker.selected + 1) % count;
        }
        if enter {
            let target = picker.matches[picker.selected].1.clone();
            self.insert_link(ctx, &target);
        }
    }

    /// Replace the `[[…` being typed with a link to `target`.
    fn insert_link(&mut self, ctx: &egui::Context, target: &Path) {
        let Some(picker) = self.link_picker.take() else { return };
        let Some(dir) = self.doc_dir() else {
            self.notify(ctx, "Save this note first: links are written relative to where it is");
            return;
        };
        let text = std::fs::read(target).map(|b| crate::document::decode_text(&b)).unwrap_or_default();
        let title = links::escape_text(&links::title_of(&text, target));
        let link = format!("[{title}]({})", links::link_to(&dir, target));
        let cursor = self.current_selection(ctx).end;
        crate::find::replace_range(&mut self.doc.text, picker.start..cursor, &link);
        self.doc.mark_changed();
        let end = picker.start + link.chars().count();
        self.select_in_editor(ctx, end..end, true);
    }

    /// After the editor: open the list when `[[` was just typed, and draw it under the cursor.
    pub(super) fn link_picker_ui(&mut self, ui: &Ui, out: &egui::text_edit::TextEditOutput) {
        if self.showing_other {
            return;
        }
        let Some(cursor) = out.cursor_range.map(|c| c.primary.index.0) else { return };
        if self.link_picker.is_none() && out.response.changed() && cursor >= 2 {
            let before: String = self.doc.text.chars().skip(cursor - 2).take(2).collect();
            if before == "[[" {
                self.link_picker = Some(LinkPicker { start: cursor - 2, ..Default::default() });
                ui.ctx().request_repaint();
                return; // the list fills in next frame
            }
        }
        let Some(picker) = &self.link_picker else { return };
        if picker.for_query.is_none() {
            return;
        }
        let caret = out.galley.pos_from_cursor(CCursor::new(cursor)).translate(out.galley_pos.to_vec2());
        let mut chosen = None;
        let no_path = self.doc.path.is_none();
        egui::Area::new(egui::Id::unique("link-picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(caret.left_bottom() + egui::vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(280.0);
                    let weak = ui.visuals().weak_text_color();
                    if no_path {
                        ui.label(RichText::new("Save this note first to link to others").color(weak));
                    } else if picker.matches.is_empty() {
                        let text = if self.folders.folder.is_some() { "No matching notes" } else { "No notes here. Open a folder to link to its notes." };
                        ui.label(RichText::new(text).color(weak));
                    }
                    for (i, (label, path)) in picker.matches.iter().enumerate() {
                        let (dir, name) = label.rsplit_once('/').map_or(("", label.as_str()), |(d, n)| (d, n));
                        let text = if dir.is_empty() { name.to_owned() } else { format!("{name}   {dir}") };
                        if ui.add(egui::Button::selectable(i == picker.selected, text).truncate()).clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                    ui.label(RichText::new("Enter to link · Esc to close").small().color(weak));
                });
            });
        if let Some(path) = chosen {
            self.insert_link(ui.ctx(), &path);
        }
    }

    /// Ctrl+click on a link in the editor opens it (hovering with Ctrl shows a hand).
    pub(super) fn follow_link_in_editor(&mut self, ui: &Ui, out: &egui::text_edit::TextEditOutput) {
        if !ui.input(|i| i.modifiers.command) || !out.response.hovered() {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
        let at = out.galley.cursor_from_pos(pos - out.galley_pos).index.0;
        let byte = crate::editing::char_to_byte(&self.doc.text, at);
        let Some(link) = links::links(&self.doc.text).into_iter().find(|l| l.whole.contains(&byte)) else { return };
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if out.response.clicked() {
            self.queue_editor_link(link.dest);
        }
    }

    pub(super) fn queue_editor_link(&mut self, dest: String) {
        self.pending_editor_link = Some((self.doc_dir(), dest));
    }

    pub(super) fn open_editor_link(&mut self, ctx: &egui::Context) {
        // Opening a note can switch tabs, so wait until paired panes have restored their state.
        if let Some((dir, dest)) = self.pending_editor_link.take() {
            self.follow_link_from(ctx, dir.as_deref(), &dest);
        }
    }

    /// Open what a link in this note points to: safe web/mail links in the browser, notes in a
    /// tab, and non-executable local files after confirmation.
    pub(super) fn follow_link(&mut self, ctx: &egui::Context, dest: &str) {
        self.follow_link_from(ctx, self.doc_dir().as_deref(), dest);
    }

    fn follow_link_from(&mut self, ctx: &egui::Context, dir: Option<&Path>, dest: &str) {
        let trimmed = dest.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
            self.notify_error(ctx, "Network share links cannot be opened from a document");
            return;
        }
        if links::is_external(trimmed) {
            if is_safe_external_url(trimmed) {
                ctx.open_url(egui::OpenUrl::new_tab(trimmed));
            } else {
                self.notify_error(ctx, "This link type is blocked for safety");
            }
            return;
        }
        let Some(target) = dir.and_then(|dir| links::resolve(dir, trimmed)) else { return };
        self.open_link_target(ctx, target);
    }

    fn open_link_target(&mut self, ctx: &egui::Context, target: PathBuf) {
        if links::is_unc_path(&target) {
            self.notify_error(ctx, "Network share links cannot be opened from a document");
        } else if !target.exists() {
            self.notify_error(ctx, format!("“{}” doesn't exist", super::file_name_of(&target)));
        } else if crate::workspace::is_document(&target) || target.is_dir() {
            self.open_path(ctx, target);
        } else if is_blocked_executable(&target) {
            self.notify_error(
                ctx,
                format!("Blocked opening “{}”: programs and scripts cannot be run from a document", super::file_name_of(&target)),
            );
        } else {
            self.pending_open_file = Some(target);
        }
    }

    /// Confirmation modal before handing a non-document local file to the OS default app.
    pub(super) fn open_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(target) = self.pending_open_file.clone() else { return };
        let mut choice = None;
        let modal = egui::Modal::new(Id::unique("open-external-file")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Open external file?");
            ui.add_space(4.0);
            ui.label("Open this file with its default program?");
            ui.add_space(4.0);
            ui.label(RichText::new(target.display().to_string()).monospace().small());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Open").strong())).clicked() {
                    choice = Some(true);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        choice = Some(false);
                    }
                });
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        if let Some(confirmed) = choice {
            self.pending_open_file = None;
            if confirmed && let Err(e) = open::that_detached(&target) {
                self.notify_error(ctx, format!("Could not open “{}”: {e}", super::file_name_of(&target)));
            }
        }
    }

    /// Intercept all preview link clicks: local `file://` links are routed through
    /// `open_link_target` (notes open in tabs, executables/UNC are blocked, other local files
    /// ask first), and only `http`/`https`/`mailto` external URLs are passed to the OS.
    pub(super) fn open_preview_links(&mut self, ctx: &egui::Context) {
        let mut targets = Vec::new();
        let mut errors = Vec::new();
        ctx.output_mut(|o| {
            o.commands.retain(|c| match c {
                egui::OutputCommand::OpenUrl(open) => {
                    let url = open.url.trim();
                    if url.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:")) {
                        match file_url_path(url) {
                            Some(path) => targets.push(path),
                            None => errors.push("Blocked an unsafe local or network file link"),
                        }
                        false
                    } else if !is_safe_external_url(url) {
                        errors.push("This link type is blocked for safety");
                        false
                    } else {
                        true
                    }
                }
                _ => true,
            });
        });
        for err in errors {
            self.notify_error(ctx, err);
        }
        for path in targets {
            self.open_link_target(ctx, path);
        }
    }

    /// After `from` was renamed to `to`: fix the links to it in every note of the folder (and
    /// every open note). Open notes are changed in the editor, the others on disk (keeping a
    /// version in the history).
    pub(super) fn update_links_after_move(&mut self, ctx: &egui::Context, from: &Path, to: &Path) {
        // Read the folder afresh: the last scan may be from before this (or an earlier) rename.
        let mut files: Vec<PathBuf> =
            self.settings.folder.as_ref().map(|root| crate::workspace::scan(root).files).unwrap_or_default();
        for path in self.tab_docs().filter_map(|d| d.path.clone()) {
            if !files.iter().any(|f| links::same_file(f, &path)) {
                files.push(path);
            }
        }
        let mut changed_files = 0;
        for file in files {
            let Some(dir) = file.parent().map(Path::to_path_buf) else { continue };
            // An open note: change it in the editor.
            let open = (0..self.tabs.len()).find(|&i| {
                let doc = if i == self.active { &self.doc } else { &self.tabs[i].doc };
                doc.path.as_deref().is_some_and(|p| links::same_file(p, &file))
            });
            if let Some(i) = open {
                let (uid, doc, disk, selection) = if i == self.active {
                    (self.tabs[i].uid, &mut self.doc, &mut self.disk.doc, &mut self.selection)
                } else {
                    let tab = &mut self.tabs[i];
                    (tab.uid, &mut tab.doc, &mut tab.disk, &mut tab.selection)
                };
                if let Some((text, _)) = links::retarget(&doc.text, &dir, from, to) {
                    disk.retargeted_links(doc, text);
                    let len = doc.text.chars().count();
                    if selection.end > len {
                        *selection = selection.start.min(len)..len;
                        let id = super::tabs::editor_id(uid);
                        if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(selection.start),
                                egui::text::CCursor::new(selection.end),
                            )));
                            state.store(ctx, id);
                        }
                    }
                    if i == self.active {
                        self.md_cache = egui_commonmark::CommonMarkCache::default();
                    }
                    changed_files += 1;
                }
                continue;
            }
            let Ok((bytes, identity)) = super::disk::read_document_file(&file) else {
                self.notify_error(ctx, format!("Could not read {} to update its links", super::file_name_of(&file)));
                continue;
            };
            let mut doc = crate::document::Document::from_bytes(String::new(), Some(file.clone()), &bytes);
            if let Some((text, _)) = links::retarget(&doc.text, &dir, from, to) {
                doc.text = text;
                match super::disk::write_file_if_unchanged(self.disk.history.as_ref(), &file, &doc, &bytes, identity) {
                    Ok(true) => changed_files += 1,
                    Ok(false) => self.notify_error(
                        ctx,
                        format!("Skipped updating links in {} because it changed on disk", super::file_name_of(&file)),
                    ),
                    Err(e) => self.notify_error(ctx, e),
                }
            }
        }
        if changed_files > 0 {
            let s = if changed_files == 1 { "" } else { "s" };
            self.notify(ctx, format!("Updated the links in {changed_files} note{s}"));
        }
    }
}

/// Only allow safe web/mail external URL schemes to be handed to the OS browser.
fn is_safe_external_url(url: &str) -> bool {
    if url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let u = url.trim();
    let before_delim = u.split(['/', '?', '#']).next().unwrap_or_default();
    let Some((scheme, _)) = before_delim.split_once(':') else { return false };
    scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("mailto")
}

/// Extensions that run code, scripts or shell shortcuts if passed to the OS default handler.
const BLOCKED_EXTENSIONS: &[&str] = &[
    "app", "appimage", "application", "bash", "bat", "cmd", "com", "command", "cpl", "csh",
    "desktop", "dll", "dmg", "drv", "exe", "gadget", "hta", "inf", "jar", "js", "jse", "ksh",
    "lnk", "msc", "msh", "msh1", "msh2", "mshxml", "msi", "msp", "msu", "ocx", "pif", "pkg",
    "ps1", "ps1xml", "ps2", "ps2xml", "psc1", "psc2", "psd1", "psm1", "reg", "run", "scf", "scr",
    "sh", "sys", "url", "vbe", "vbs", "wsf", "wsh", "zsh",
];

fn is_blocked_executable(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && BLOCKED_EXTENSIONS.iter().any(|b| ext.eq_ignore_ascii_case(b))
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.is_file()
            && (meta.permissions().mode() & 0o111 != 0)
        {
            return true;
        }
    }
    false
}

/// The local path of a `file:///…` (or `file://localhost/…`) URL. Rejects remote hosts / UNC.
fn file_url_path(url: &str) -> Option<PathBuf> {
    if !url.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://")) {
        return None;
    }
    let rest = &url[7..];
    let rest = rest.split(['#', '?']).next().unwrap_or_default();
    // Require empty authority (`file:///...`) or `localhost` (`file://localhost/...`).
    let path_part = if let Some(after_slash) = rest.strip_prefix('/') {
        after_slash
    } else if let Some((host, after_slash)) = rest.split_once('/')
        && host.eq_ignore_ascii_case("localhost")
    {
        after_slash
    } else {
        return None;
    };
    let decoded = links::percent_decode(path_part);
    if decoded.starts_with('/') || decoded.starts_with('\\') {
        return None; // e.g. `file:////server/share/...` (UNC)
    }
    // file:///C:/x → C:/x on Windows; file:///home/x → /home/x elsewhere.
    let path = if cfg!(windows) {
        decoded
    } else {
        format!("/{decoded}")
    };
    let pb = PathBuf::from(path);
    (!links::is_unc_path(&pb)).then_some(pb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls() {
        let p = file_url_path("file:///C:/notes/my%20plan.md#goals").unwrap();
        if cfg!(windows) {
            assert_eq!(p, PathBuf::from("C:/notes/my plan.md"));
        } else {
            assert_eq!(p, PathBuf::from("/C:/notes/my plan.md"));
        }
        assert!(file_url_path("file://localhost/C:/notes/a.md").is_some());
        assert_eq!(file_url_path("file://attacker.example/share/a.exe"), None);
        assert_eq!(file_url_path("file:////attacker.example/share/a.exe"), None);
        assert_eq!(file_url_path("https://x.org/a.md"), None);
    }

    #[test]
    fn external_scheme_and_executable_filters() {
        assert!(is_safe_external_url("https://example.com"));
        assert!(is_safe_external_url("http://example.com/a"));
        assert!(is_safe_external_url("mailto:test@example.com"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("java\tscript:alert(1)"));
        assert!(!is_safe_external_url("file:///C:/Windows/cmd.exe"));
        assert!(!is_safe_external_url("ms-msdt:/id"));
        assert!(!is_safe_external_url("smb://evil/share"));

        assert!(is_blocked_executable(Path::new("run.bat")));
        assert!(is_blocked_executable(Path::new("payload.EXE")));
        assert!(is_blocked_executable(Path::new("evil.ps1")));
        assert!(is_blocked_executable(Path::new("shortcut.lnk")));
        assert!(is_blocked_executable(Path::new("script.sh")));
        assert!(!is_blocked_executable(Path::new("manual.pdf")));
        assert!(!is_blocked_executable(Path::new("photo.png")));
    }
}

/// A link from another note to the current one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Backlink {
    pub file: PathBuf,
    pub line: usize,
    pub text: String,
}

/// The notes that link to a note, worked out on a background thread.
#[derive(Default)]
pub(super) struct Backlinks {
    /// (note, number of files, open notes' revisions) the result is for.
    key: Option<(PathBuf, usize, u64)>,
    running: Option<std::sync::mpsc::Receiver<Vec<Backlink>>>,
    pub result: Vec<Backlink>,
}

/// Every link in `files` (or in `open`, the text of notes open with changes) to `target`.
pub(super) fn find_backlinks(files: &[PathBuf], open: &[(PathBuf, String)], target: &Path) -> Vec<Backlink> {
    let mut out = Vec::new();
    for file in files {
        if links::same_file(file, target) {
            continue;
        }
        let text = match open.iter().find(|(p, _)| links::same_file(p, file)) {
            Some((_, text)) => text.clone(),
            None => match std::fs::read(file) {
                Ok(bytes) if bytes.len() < 8 << 20 => crate::document::decode_text(&bytes),
                _ => continue,
            },
        };
        let Some(dir) = file.parent() else { continue };
        for link in links::links(&text) {
            if links::resolve(dir, &link.dest).is_some_and(|t| links::same_file(&t, target)) {
                let line = links::line_of(&text, link.whole.start);
                let line_text = text.lines().nth(line).unwrap_or_default().trim().to_owned();
                out.push(Backlink { file: file.clone(), line, text: line_text });
            }
        }
    }
    out
}

impl DotMdPadApp {
    /// Start working out the links to the current note, if anything changed.
    fn refresh_backlinks(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.backlinks.running
            && let Ok(result) = rx.try_recv()
        {
            self.backlinks.result = result;
            self.backlinks.running = None;
        }
        let (Some(target), Some(folder)) = (self.doc.path.clone(), self.folders.folder.as_ref()) else {
            self.backlinks.result.clear();
            self.backlinks.key = None;
            return;
        };
        let revisions = self.tab_docs().map(|d| d.revision).sum();
        let key = (target.clone(), folder.files.len(), revisions);
        if self.backlinks.key.as_ref() == Some(&key) || self.backlinks.running.is_some() {
            return;
        }
        self.backlinks.key = Some(key);
        let files = folder.files.clone();
        let open: Vec<(PathBuf, String)> =
            self.tab_docs().filter(|d| d.is_dirty()).filter_map(|d| d.path.clone().map(|p| (p, d.text.clone()))).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(find_backlinks(&files, &open, &target));
            ctx.request_repaint();
        });
        self.backlinks.running = Some(rx);
    }

    /// The sidebar's Links view: notes that link here, and the links in this note.
    pub(super) fn links_view(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_backlinks(&ctx);
        let weak = ui.visuals().weak_text_color();
        let mut open: Option<(PathBuf, usize)> = None;
        let mut follow: Option<String> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.label(RichText::new("LINKS TO THIS NOTE").small().strong().color(weak));
            if self.doc.path.is_none() {
                ui.label(RichText::new("This note isn't saved yet.").color(weak));
            } else if self.backlinks.result.is_empty() {
                let text = if self.backlinks.running.is_some() { "Looking…" } else { "No other note in the folder links here." };
                ui.label(RichText::new(text).color(weak));
            }
            let folder = self.folders.folder.as_ref();
            for link in &self.backlinks.result {
                let name = folder.map_or_else(|| super::file_name_of(&link.file), |f| f.relative(&link.file));
                let resp = ui
                    .add(egui::Button::new(RichText::new(&name).strong()).frame(false).truncate())
                    .on_hover_text(format!("Line {}: {}", link.line + 1, link.text));
                ui.label(RichText::new(&link.text).small().color(weak));
                if resp.clicked() {
                    open = Some((link.file.clone(), link.line));
                }
            }
            ui.add_space(10.0);
            ui.label(RichText::new("LINKS IN THIS NOTE").small().strong().color(weak));
            let dir = self.doc_dir();
            let outgoing = links::links(&self.doc.text);
            if outgoing.is_empty() {
                ui.label(RichText::new("No links yet. Type [[ to link to another note.").color(weak));
            }
            for link in outgoing {
                let missing = dir
                    .as_ref()
                    .and_then(|d| links::resolve(d, &link.dest))
                    .is_some_and(|t| !t.exists());
                let mut text = RichText::new(&link.dest);
                if missing {
                    text = text.color(ui.visuals().error_fg_color);
                }
                let tip = if missing { "This file doesn't exist" } else { "Open" };
                if ui.add(egui::Button::new(text).frame(false).truncate()).on_hover_text(tip).clicked() {
                    follow = Some(link.dest.clone());
                }
            }
        });
        if let Some((file, line)) = open {
            self.open_path(&ctx, file);
            self.show_line_in_editor(&ctx, line);
            self.toast = None;
        }
        if let Some(dest) = follow {
            self.follow_link(&ctx, &dest);
        }
    }
}
