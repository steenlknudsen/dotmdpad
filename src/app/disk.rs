//! Desktop file handling: adding images, crash recovery, auto-save, and noticing when another
//! program changes an open file. Auto-save, watching and recovery cover every tab, not just
//! the visible one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use egui::{Align, Id, Layout, RichText};

use super::tabs::{Tab, editor_id};
use super::{DotMdPadApp, ToastAction, dialog_frame};
use crate::document::Document;
use crate::history::History;
use crate::recovery::{Recovery, Snapshot};
use crate::settings::ViewMode;
use crate::{editing, images, platform};

/// Seconds after the last change before a recovery copy is written.
const SNAPSHOT_DELAY: f64 = 2.0;
/// Seconds after the last change before auto-save writes the file.
pub(super) const AUTOSAVE_DELAY: f64 = 1.5;
/// How often to look at the files on disk, in seconds.
const WATCH_INTERVAL: f64 = 1.0;

/// An image to add to the document.
pub enum NewImage {
    Pasted(Arc<egui::ColorImage>),
    Files(Vec<PathBuf>),
}

/// A file's modification time and size, to notice changes made by other programs.
type Stamp = (SystemTime, u64);

fn stamp_of(path: &Path) -> std::io::Result<Stamp> {
    let meta = std::fs::metadata(path)?;
    Ok((meta.modified()?, meta.len()))
}

fn repaint_in(ctx: &egui::Context, seconds: f64) {
    ctx.request_repaint_after(Duration::from_secs_f64(seconds.max(0.05)));
}

/// Write `doc` to `path`, keeping a version in the history.
pub fn write_file(history: Option<&History>, path: &Path, doc: &Document) -> Result<(), String> {
    // What the file held before, in case it is the first version the history sees.
    let before = history.and_then(|_| std::fs::read(path).ok()).map(|b| Document::from_bytes(String::new(), None, &b).text);
    platform::write(path, doc.contents_for_saving())?;
    if let Some(history) = history
        && let Err(e) = history.record_save(path, before.as_deref(), &doc.text, SystemTime::now())
    {
        log::warn!("Could not keep a version of {}: {e}", path.display());
    }
    Ok(())
}

/// Disk state of one document.
#[derive(Default)]
pub struct DocDisk {
    /// Document revision of the last recovery copy (or of the last clean state).
    snapshot_revision: u64,
    /// When the document last changed: (revision, time in seconds).
    changed: (u64, f64),
    /// The file on disk as last seen.
    stamp: Option<Stamp>,
    /// The file changed on disk while there were unsaved changes here.
    pub conflict: Option<Document>,
    /// Auto-save failed for this revision: don't retry until the next change.
    autosave_failed: Option<u64>,
    /// The file was deleted or moved by another program: auto-save must not bring it back,
    /// only an explicit save does.
    missing: bool,
    /// Restored from crash recovery at this revision: hold off on auto-save until the user
    /// saves, discards, or edits this tab again.
    recovered_revision: Option<u64>,
}

impl DocDisk {
    /// The document was loaded from or saved to `path`: remember how the file looks now.
    pub fn remember(&mut self, path: Option<&Path>) {
        self.stamp = path.and_then(|p| stamp_of(p).ok());
        self.conflict = None;
        self.autosave_failed = None;
        self.missing = false;
        self.recovered_revision = None;
    }
}

#[derive(Default)]
pub struct DiskState {
    recovery: Option<Recovery>,
    pub history: Option<History>,
    /// The active tab's disk state (the others are in their tabs).
    pub doc: DocDisk,
    next_check: f64,
    was_focused: bool,
    /// Tabs restored from a session that ended without saving (for "Discard").
    recovered: Vec<u64>,
}

impl DiskState {
    /// Start crash recovery and version history in the data folder `dir`. Also returns the
    /// unsaved work left behind by sessions that ended without saving.
    pub fn start(dir: Option<PathBuf>) -> (Self, Vec<Snapshot>) {
        let history = dir.as_ref().map(|d| History::new(d.join("history")));
        let recovery = match dir.map(|d| Recovery::start(d.join("recovery"))) {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                log::warn!("Crash recovery is off: {e}");
                None
            }
            None => None,
        };
        let recovered = recovery.as_ref().map(|r| r.take_orphans(|_| true)).unwrap_or_default();
        (Self { recovery, history, ..Self::default() }, recovered)
    }

    /// The active document was loaded from or saved to `path`.
    pub fn remember(&mut self, path: Option<&Path>) {
        self.doc.remember(path);
    }

    /// A tab was closed: drop its recovery copy.
    pub fn forget(&mut self, uid: u64) {
        if let Some(r) = &mut self.recovery {
            r.clear(uid);
        }
        self.recovered.retain(|&u| u != uid);
    }

    /// Normal exit: forget all recovery copies.
    pub fn finish(&mut self) {
        self.recovery = None;
    }

    /// Simulate a crash (tests): keep the copies on disk, release the lock.
    #[cfg(test)]
    pub fn crash(&mut self) {
        if let Some(r) = self.recovery.take() {
            r.crash();
        }
    }
}

/// What happened to one tab's file during a check.
enum Watched {
    Nothing,
    Reloaded,
    Conflict,
    Deleted,
}

/// Look at a tab's file on disk and react to changes made by other programs, keeping their
/// version in the history.
fn watch(tab: &mut Tab, history: Option<&History>) -> Watched {
    let Some(path) = tab.doc.path.clone() else { return Watched::Nothing };
    if tab.disk.conflict.is_some() {
        return Watched::Nothing;
    }
    match stamp_of(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if tab.disk.stamp.take().is_some() {
                tab.doc.set_saved_text(String::new());
                tab.disk.missing = true;
                return Watched::Deleted;
            }
            Watched::Nothing
        }
        Err(_) => Watched::Nothing,
        Ok(stamp) if Some(stamp) == tab.disk.stamp => Watched::Nothing,
        Ok(stamp) => {
            tab.disk.stamp = Some(stamp);
            let Ok(bytes) = std::fs::read(&path) else { return Watched::Nothing };
            let mut fresh = Document::from_bytes(tab.doc.name.clone(), Some(path.clone()), &bytes);
            if fresh.text == tab.doc.saved_text() {
                return Watched::Nothing; // only touched
            }
            if let Some(history) = history
                && let Err(e) = history.record_outside_change(&path, &fresh.text, SystemTime::now())
            {
                log::warn!("Could not keep a version of {}: {e}", path.display());
            }
            if tab.doc.is_dirty() {
                tab.disk.conflict = Some(fresh);
                return Watched::Conflict;
            }
            fresh.revision = tab.doc.revision + 1;
            tab.doc = fresh;
            let len = tab.doc.text.chars().count();
            tab.selection = tab.selection.start.min(len)..tab.selection.end.min(len);
            tab.disk.remember(Some(&path));
            Watched::Reloaded
        }
    }
}

/// Auto-save a tab once it has been left alone for a moment (or the window lost focus).
/// Returns how long to wait before trying again, or an error to show.
fn autosave(tab: &mut Tab, now: f64, lost_focus: bool, history: Option<&History>) -> Result<Option<f64>, String> {
    let Some(path) = tab.doc.path.clone() else { return Ok(None) };
    if !tab.doc.is_dirty()
        || tab.disk.missing
        || tab.disk.conflict.is_some()
        || tab.disk.autosave_failed == Some(tab.doc.revision)
        || tab.disk.recovered_revision == Some(tab.doc.revision)
    {
        return Ok(None);
    }
    let idle = now - tab.disk.changed.1;
    if idle < AUTOSAVE_DELAY && !lost_focus {
        return Ok(Some(AUTOSAVE_DELAY - idle));
    }
    // Never overwrite changes another program just made (or recreate a file we never saw on disk).
    let Some(expected) = tab.disk.stamp else {
        return Ok(None);
    };
    if stamp_of(&path).ok() != Some(expected) {
        return Ok(Some(0.0));
    }
    match write_file(history, &path, &tab.doc) {
        Ok(()) => {
            tab.doc.mark_saved();
            tab.disk.remember(Some(&path));
            Ok(None)
        }
        Err(e) => {
            tab.disk.autosave_failed = Some(tab.doc.revision);
            Err(format!("Auto-save failed. {e}"))
        }
    }
}

/// Keep a recovery copy of a tab's unsaved changes. Returns how long to wait, if waiting.
fn keep_recovery_copy(tab: &mut Tab, recovery: &mut Recovery, now: f64) -> Option<f64> {
    if !tab.doc.is_dirty() {
        recovery.clear(tab.uid);
        tab.disk.snapshot_revision = tab.doc.revision;
        return None;
    }
    if tab.disk.snapshot_revision == tab.doc.revision {
        return None;
    }
    let idle = now - tab.disk.changed.1;
    if idle < SNAPSHOT_DELAY {
        return Some(SNAPSHOT_DELAY - idle);
    }
    let snapshot =
        Snapshot { path: tab.doc.path.clone(), name: tab.doc.name.clone(), crlf: tab.doc.crlf, text: tab.doc.text.clone() };
    if let Err(e) = recovery.write(tab.uid, &snapshot) {
        log::warn!("Could not write the recovery copy: {e}");
    }
    tab.disk.snapshot_revision = tab.doc.revision;
    None
}

impl DotMdPadApp {
    // -----------------------------------------------------------------------
    // Images
    // -----------------------------------------------------------------------

    /// Store pasted or dropped images next to the document and link them at the cursor,
    /// each on a line of its own.
    pub(super) fn add_images(&mut self, ctx: &egui::Context, image: NewImage) {
        let Some(dir) = self.doc_dir() else {
            self.pending_image = Some(image);
            self.notify_with_action(
                ctx,
                "Save the document first, so the image can be stored next to it.",
                "Save…",
                ToastAction::SaveForImage,
            );
            return;
        };
        let results = match image {
            NewImage::Pasted(img) => vec![images::add_pasted(&dir, &img, SystemTime::now())],
            NewImage::Files(paths) => paths.iter().map(|p| images::add_file(&dir, p)).collect(),
        };
        let mut markdown = Vec::new();
        let mut copied = Vec::new();
        let mut error = None;
        for result in results {
            match result {
                Ok(added) => {
                    markdown.push(added.markdown);
                    copied.extend(added.copied_to);
                }
                Err(e) => error = Some(e),
            }
        }
        if !markdown.is_empty() {
            self.insert_lines_at_cursor(ctx, &markdown.join("\n"));
        }
        if let Some(e) = error {
            self.notify_error(ctx, e);
        } else {
            let added = markdown.len();
            self.notify(
                ctx,
                match copied.as_slice() {
                    [] if added == 1 => "Image added".to_owned(),
                    [] => format!("{added} images added"),
                    [one] => format!("Image saved as {one}"),
                    many => format!("{} images saved in {}/", many.len(), images::IMAGE_DIR),
                },
            );
        }
    }

    /// Run after the document was saved via the "Save…" button of the image notification.
    pub(super) fn save_for_image(&mut self, ctx: &egui::Context) {
        if self.save(ctx)
            && let Some(image) = self.pending_image.take()
        {
            self.add_images(ctx, image);
        }
    }

    /// Replace the selection with `text`, on lines of its own, and put the cursor after it.
    pub(super) fn insert_lines_at_cursor(&mut self, ctx: &egui::Context, text: &str) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        let sel = self.current_selection(ctx);
        let bytes = editing::char_to_byte(&self.doc.text, sel.start)..editing::char_to_byte(&self.doc.text, sel.end);
        let mut block = text.to_owned();
        if self.doc.text[..bytes.start].chars().next_back().is_some_and(|c| c != '\n') {
            block.insert(0, '\n');
        }
        if self.doc.text[bytes.end..].chars().next().is_some_and(|c| c != '\n') {
            block.push('\n');
        }
        self.doc.text.replace_range(bytes, &block);
        self.doc.mark_changed();
        let caret = sel.start + block.chars().count();
        self.select_in_editor(ctx, caret..caret, true);
    }

    /// Handle images pasted from the clipboard and image files dropped on the window.
    /// Returns the dropped files that are not images (documents to open).
    pub(super) fn take_new_images(&mut self, ctx: &egui::Context) -> Vec<egui::DroppedFileHandle> {
        let pasted = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PasteImage(img) => Some(img.clone()),
                _ => None,
            })
        });
        // Only when the editor (or nothing else) has the keyboard: not while typing in a dialog.
        if let Some(img) = pasted
            && ctx.memory(|m| m.focused().is_none_or(|id| id == self.editor_id))
        {
            self.add_images(ctx, NewImage::Pasted(img));
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let (pictures, others): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|f| images::is_image(f.path()));
        if !pictures.is_empty() {
            let paths = pictures.iter().map(|f| f.path().to_path_buf()).collect();
            self.add_images(ctx, NewImage::Files(paths));
        }
        others
    }

    // -----------------------------------------------------------------------
    // Recovery, auto-save and watching the files
    // -----------------------------------------------------------------------

    /// Bring back unsaved work from sessions that ended without saving: into the tab that
    /// already shows the file, or into a new tab.
    pub(super) fn restore(&mut self, ctx: &egui::Context, snapshots: Vec<Snapshot>) {
        let count = snapshots.len();
        for snapshot in snapshots {
            let mut file_missing = false;
            match snapshot.path.as_deref().and_then(|p| self.tab_with_path(p)) {
                Some(index) => self.activate(ctx, index),
                None => {
                    let on_disk = snapshot.path.as_ref().and_then(|p| std::fs::read(p).ok());
                    file_missing = snapshot.path.is_some() && on_disk.is_none();
                    let doc = match (&snapshot.path, on_disk) {
                        (Some(path), Some(bytes)) => {
                            Document::from_bytes(snapshot.name.clone(), Some(path.clone()), &bytes)
                        }
                        (path, _) => {
                            let mut doc = Document::default();
                            doc.name.clone_from(&snapshot.name);
                            doc.path.clone_from(path);
                            doc
                        }
                    };
                    self.open_in_tab(ctx, doc);
                }
            }
            self.doc.crlf = snapshot.crlf;
            self.doc.text = snapshot.text;
            self.doc.mark_changed();
            // The old copy was taken over: write this session's copy right away, and don't
            // auto-save over the file on disk until the user edits or saves it.
            self.disk.doc.changed = (self.doc.revision, f64::NEG_INFINITY);
            self.disk.doc.recovered_revision = Some(self.doc.revision);
            if file_missing {
                self.disk.doc.missing = true;
            }
            self.disk.recovered.push(self.active_uid());
        }
        if count > 0 {
            let what = if count == 1 { self.doc.name.clone() } else { format!("{count} documents") };
            self.notify_with_action(
                ctx,
                format!("Recovered unsaved changes to {what} from your last session"),
                "Discard",
                ToastAction::DiscardRecovered,
            );
        }
    }

    /// Throw away recovered changes: back to the file on disk, or close new documents.
    pub(super) fn discard_recovered(&mut self, ctx: &egui::Context) {
        for uid in std::mem::take(&mut self.disk.recovered) {
            let Some(index) = self.tabs.iter().position(|t| t.uid == uid) else { continue };
            self.activate(ctx, index);
            match self.doc.path.clone().map(|p| (std::fs::read(&p), p)) {
                Some((Ok(bytes), path)) => {
                    let name = self.doc.name.clone();
                    self.load(ctx, Document::from_bytes(name, Some(path), &bytes));
                }
                _ => self.remove_active_tab(ctx),
            }
        }
        self.notify(ctx, "Recovered changes discarded");
    }

    /// Called every frame: auto-save, look for outside changes and keep recovery copies,
    /// for every tab.
    pub(super) fn disk_tick(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let lost_focus = std::mem::replace(&mut self.disk.was_focused, focused) && !focused;
        let check_files = self.pending.is_none() && now >= self.disk.next_check;
        if check_files {
            self.disk.next_check = now + WATCH_INTERVAL;
        }
        let mut wake = self.tab_docs().any(|d| d.path.is_some()).then_some(self.disk.next_check - now);
        let mut wait = |seconds: f64| wake = Some(wake.map_or(seconds, |w: f64| w.min(seconds)));

        self.park();
        let auto_save = self.settings.auto_save;
        let mut messages: Vec<(bool, String)> = Vec::new();
        let mut reloaded: Vec<(u64, std::ops::Range<usize>)> = Vec::new();
        let Self { tabs, disk, .. } = self;
        for tab in tabs.iter_mut() {
            if tab.doc.revision != tab.disk.changed.0 {
                tab.disk.changed = (tab.doc.revision, now);
                if tab.disk.recovered_revision != Some(tab.doc.revision) {
                    tab.disk.recovered_revision = None;
                }
            }
            if check_files {
                match watch(tab, disk.history.as_ref()) {
                    Watched::Reloaded => {
                        reloaded.push((tab.uid, tab.selection.clone()));
                        messages.push((false, format!("Reloaded {}: it was changed by another program", tab.doc.name)));
                    }
                    Watched::Deleted => messages.push((
                        true,
                        format!("“{}” was deleted or moved by another program. Save to keep it.", tab.doc.name),
                    )),
                    Watched::Conflict | Watched::Nothing => {}
                }
            }
            if auto_save {
                match autosave(tab, now, lost_focus, disk.history.as_ref()) {
                    Ok(Some(seconds)) => wait(seconds),
                    Ok(None) => {}
                    Err(e) => messages.push((true, e)),
                }
            }
            if let Some(recovery) = &mut disk.recovery
                && let Some(seconds) = keep_recovery_copy(tab, recovery, now)
            {
                wait(seconds);
            }
        }
        self.unpark();

        // Keep each reloaded tab's cursor inside its (possibly shorter) text.
        for (uid, sel) in reloaded {
            let id = editor_id(uid);
            if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
                let range = egui::text::CCursorRange::two(
                    egui::text::CCursor::new(sel.start),
                    egui::text::CCursor::new(sel.end),
                );
                state.cursor.set_char_range(Some(range));
                state.store(ctx, id);
            }
            if uid == self.active_uid() {
                self.md_cache = egui_commonmark::CommonMarkCache::default();
            }
        }
        for (error, text) in messages {
            if error { self.notify_error(ctx, text) } else { self.notify(ctx, text) }
        }
        if let Some(seconds) = wake {
            repaint_in(ctx, seconds);
        }
    }

    /// "The file changed on disk" question for the active tab, when it has unsaved changes too.
    pub(super) fn disk_dialogs(&mut self, ctx: &egui::Context) {
        if self.disk.doc.conflict.is_none() {
            return;
        }
        let mut choice = None;
        let modal = egui::Modal::new(Id::unique("file-changed")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("File changed on disk");
            ui.add_space(4.0);
            ui.label(format!(
                "“{}” was changed by another program, and you have unsaved changes here.",
                self.doc.name
            ));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Reload from disk").on_hover_text("Discard your changes").clicked() {
                    choice = Some(true);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(RichText::new("Keep my version").strong())
                        .on_hover_text("Saving will replace the other program's changes")
                        .clicked()
                    {
                        choice = Some(false);
                    }
                });
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        if let Some(reload) = choice {
            self.resolve_conflict(ctx, reload);
        }
    }

    /// Answer the "file changed on disk" question for the active tab.
    pub(super) fn resolve_conflict(&mut self, ctx: &egui::Context, reload: bool) {
        let Some(mut fresh) = self.disk.doc.conflict.take() else { return };
        if reload {
            let sel = self.selection.clone();
            fresh.revision = self.doc.revision + 1;
            self.doc = fresh;
            self.md_cache = egui_commonmark::CommonMarkCache::default();
            let len = self.char_count();
            self.select_in_editor(ctx, sel.start.min(len)..sel.end.min(len), false);
            self.scroll_to_cursor = false;
            let path = self.doc.path.clone();
            self.disk.remember(path.as_deref());
        } else {
            // The file now holds the other version: ours stays unsaved until saved.
            self.doc.set_saved_text(fresh.text);
        }
    }
}
