//! The folder sidebar (desktop): the Markdown files in a folder, with new/rename/delete,
//! "Go to File" and "Find in Folder".

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use egui::text::LayoutJob;
use egui::{Align, Id, Key, Layout, Modifiers, RichText, ScrollArea, TextEdit, TextFormat, Ui};

use super::tabs::FILE_MANAGER;
use super::{DotMdPadApp, dialog_frame, file_name_of};
use crate::settings::ViewMode;
use crate::workspace::{self, Folder, Node, SearchResult};

/// Stop a search after this many matches.
const MAX_HITS: usize = 2000;
/// Wait this long after typing before searching (seconds).
const SEARCH_DELAY: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SidebarView {
    #[default]
    Files,
    Search,
    /// Links to and from the current note.
    Links,
}

#[derive(Default)]
pub(super) struct FolderState {
    /// The last scan of `settings.folder`.
    pub(super) folder: Option<Folder>,
    scanning: Option<Receiver<Folder>>,
    /// Scan again when the running scan is done (something changed meanwhile).
    rescan: bool,
    was_focused: bool,
    pub view: SidebarView,
    pub(super) search: SearchState,
    pub go_to: Option<GoToFile>,
    naming: Option<Naming>,
    deleting: Option<PathBuf>,
}

impl FolderState {
    pub(super) fn has_modal_open(&self) -> bool {
        self.go_to.is_some() || self.naming.is_some() || self.deleting.is_some()
    }
}

#[derive(Default)]
pub(super) struct SearchState {
    pub(super) query: String,
    case_sensitive: bool,
    focus: bool,
    /// When to start the search the user is typing.
    due: Option<f64>,
    running: Option<SearchJob>,
    /// The query the results are for, and the results.
    pub(super) result: Option<(String, SearchResult)>,
}

struct SearchJob {
    root: PathBuf,
    query: String,
    case_sensitive: bool,
    receiver: Receiver<SearchResult>,
    cancel: Arc<AtomicBool>,
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The "Go to File" box.
#[derive(Default)]
pub(super) struct GoToFile {
    query: String,
    selected: usize,
    /// Matches for `for_query`: (label, path).
    matches: Vec<(String, PathBuf)>,
    for_query: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NamingKind {
    NewFile,
    NewFolder,
    Rename,
}

/// The "name?" dialog for a new file or folder (`target` is the folder to create it in), or
/// for renaming `target`.
struct Naming {
    kind: NamingKind,
    target: PathBuf,
    name: String,
    error: Option<String>,
    focus: bool,
}

/// Something done from the sidebar, run after drawing it.
pub(super) enum Command {
    Open(PathBuf),
    OpenHit { path: PathBuf, line: usize, start: usize, end: usize },
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    CopyPath(PathBuf),
    Reveal(PathBuf),
}

impl DotMdPadApp {
    // -----------------------------------------------------------------------
    // Opening and scanning
    // -----------------------------------------------------------------------

    /// Show a folder picker and open the chosen folder in the sidebar.
    pub(super) fn open_folder_dialog(&mut self, ctx: &egui::Context) {
        let start = self.settings.folder.clone().or_else(|| self.doc_dir());
        let mut dialog = rfd::FileDialog::new().set_title("Open Folder");
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_folder() {
            self.set_folder(ctx, path);
        }
    }

    /// Show `path` in the sidebar.
    pub(super) fn set_folder(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let changed = self.settings.folder.as_ref() != Some(&path);
        if changed {
            self.folders.folder = None;
            self.backlinks = Default::default();
        }
        self.settings.folder = Some(path);
        self.settings.show_folder = true;
        self.scan_folder(ctx);
        if changed {
            self.start_search(ctx);
        }
    }

    pub(super) fn close_folder(&mut self) {
        self.settings.folder = None;
        self.folders = FolderState::default();
        self.backlinks = Default::default();
    }

    /// Show or hide the sidebar (asking for a folder if none is open).
    pub(super) fn toggle_folder(&mut self, ctx: &egui::Context) {
        if self.settings.folder.is_none() {
            self.open_folder_dialog(ctx);
        } else {
            self.settings.show_folder = !self.settings.show_folder;
            if self.settings.show_folder {
                self.scan_folder(ctx);
            }
        }
    }

    pub(super) fn folder_visible(&self) -> bool {
        self.settings.show_folder && self.settings.folder.is_some()
    }

    /// Read the folder again (on a background thread: it may be big).
    pub(super) fn scan_folder(&mut self, ctx: &egui::Context) {
        let Some(root) = self.settings.folder.clone() else { return };
        if self.folders.scanning.is_some() {
            self.folders.rescan = true;
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(workspace::scan(&root));
            ctx.request_repaint();
        });
        self.folders.scanning = Some(rx);
    }

    /// Wait for scans and searches; look at the folder again when the window gets the focus
    /// back (files may have been changed in other programs).
    pub(super) fn folder_tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.folders.scanning
            && let Ok(folder) = rx.try_recv()
        {
            self.folders.scanning = None;
            // Ignore a scan of a folder that was closed or replaced meanwhile.
            if self.settings.folder.as_ref() == Some(&folder.root) {
                self.folders.folder = Some(folder);
                self.backlinks = Default::default();
                self.folders.go_to.iter_mut().for_each(|g| g.for_query = None);
            }
            if std::mem::take(&mut self.folders.rescan) {
                self.scan_folder(ctx);
            }
        }
        let search = &mut self.folders.search;
        if let Some(job) = &search.running {
            match job.receiver.try_recv() {
                Ok(result) => {
                    if self.settings.folder.as_ref() == Some(&job.root)
                        && search.query == job.query
                        && search.case_sensitive == job.case_sensitive
                    {
                        search.result = Some((job.query.clone(), result));
                    }
                    search.running = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => search.running = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(due) = self.folders.search.due {
            let now = ctx.input(|i| i.time);
            if now >= due {
                self.folders.search.due = None;
                self.start_search(ctx);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(due - now));
            }
        }

        let focused = ctx.input(|i| i.focused);
        if focused && !self.folders.was_focused && self.folder_visible() {
            self.scan_folder(ctx);
        }
        self.folders.was_focused = focused;
        if self.folder_visible() && self.folders.folder.is_none() && self.folders.scanning.is_none() {
            self.scan_folder(ctx);
        }
    }

    // -----------------------------------------------------------------------
    // Find in Folder
    // -----------------------------------------------------------------------

    /// Show the search box in the sidebar.
    pub(super) fn find_in_folder(&mut self, ctx: &egui::Context) {
        if self.settings.folder.is_none() {
            self.open_folder_dialog(ctx);
            if self.settings.folder.is_none() {
                return;
            }
        }
        self.settings.show_folder = true;
        self.folders.view = SidebarView::Search;
        self.folders.search.focus = true;
        // Start with the selected text, like Find does.
        let sel = self.current_selection(ctx);
        if !sel.is_empty() && sel.len() < 200 {
            let start = crate::editing::char_to_byte(&self.doc.text, sel.start);
            let end = crate::editing::char_to_byte(&self.doc.text, sel.end);
            let selected = &self.doc.text[start..end];
            if !selected.contains('\n') {
                self.folders.search.query = selected.to_owned();
                self.start_search(ctx);
            }
        }
    }

    pub(super) fn start_search(&mut self, ctx: &egui::Context) {
        self.folders.search.running = None;
        self.folders.search.result = None;
        self.folders.search.due = None;
        let query = self.folders.search.query.clone();
        let Some(root) = self.settings.folder.clone().filter(|_| !query.is_empty()) else { return };
        let Some(folder) = &self.folders.folder else {
            // Not scanned yet: try again shortly.
            self.folders.search.due = Some(ctx.input(|i| i.time) + SEARCH_DELAY);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(SEARCH_DELAY));
            return;
        };
        let files = folder.files.clone();
        let case = self.folders.search.case_sensitive;
        // Open documents with unsaved changes are searched as they are in the editor.
        let open: HashMap<PathBuf, String> = self
            .tab_docs()
            .filter(|d| d.is_dirty())
            .filter_map(|d| d.path.clone().map(|p| (p, d.text.clone())))
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (stop, worker_ctx, worker_query) = (cancel.clone(), ctx.clone(), query.clone());
        std::thread::spawn(move || {
            let result = workspace::search(&files, &worker_query, case, &open, &stop, MAX_HITS);
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send(result);
                worker_ctx.request_repaint();
            }
        });
        self.folders.search.running = Some(SearchJob { root, query, case_sensitive: case, receiver: rx, cancel });
    }

    // -----------------------------------------------------------------------
    // The sidebar
    // -----------------------------------------------------------------------

    pub(super) fn folder_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(root) = self.settings.folder.clone() else { return };
        let mut commands = Vec::new();
        let weak = ui.visuals().weak_text_color();

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let title = RichText::new(file_name_of(&root).to_uppercase()).small().strong().color(weak);
            ui.label(title).on_hover_text(root.display().to_string());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let small = |ui: &mut Ui, icon: &str, tip: &str| ui.add(egui::Button::new(icon).frame(false)).on_hover_text(tip);
                if small(ui, "🗙", "Close folder").clicked() {
                    self.close_folder();
                }
                if small(ui, "⟳", "Refresh").clicked() {
                    self.scan_folder(&ctx);
                }
                if small(ui, "🗀", "New folder…").clicked() {
                    commands.push(Command::NewFolder(root.clone()));
                }
                if small(ui, "🗋", "New file…").clicked() {
                    commands.push(Command::NewFile(root.clone()));
                }
            });
        });
        if self.settings.folder.is_none() {
            return; // closed just now
        }
        ui.horizontal(|ui| {
            for (view, label) in [(SidebarView::Files, "Files"), (SidebarView::Search, "Search"), (SidebarView::Links, "Links")] {
                if ui.selectable_label(self.folders.view == view, label).clicked() {
                    self.folders.view = view;
                    self.folders.search.focus = view == SidebarView::Search;
                }
            }
        });
        ui.separator();

        match self.folders.view {
            SidebarView::Files => self.file_tree(ui, &mut commands),
            SidebarView::Search => self.search_view(ui, &mut commands),
            SidebarView::Links => self.links_view(ui),
        }
        for command in commands {
            self.run_folder_command(&ctx, command);
        }
    }

    fn file_tree(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let weak = ui.visuals().weak_text_color();
        let Some(folder) = &self.folders.folder else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading the folder…").color(weak));
            });
            return;
        };
        let active = self.doc.path.clone();
        let open: Vec<PathBuf> = self.tab_docs().filter_map(|d| d.path.clone()).collect();
        let root = folder.root.clone();
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            if folder.tree.is_empty() {
                ui.label(RichText::new("No Markdown files here yet.").color(weak));
                if ui.button("New File…").clicked() {
                    commands.push(Command::NewFile(root.clone()));
                }
            }
            tree_ui(ui, &folder.tree, active.as_deref(), &open, commands);
            if folder.truncated {
                ui.label(RichText::new("This folder is very big: not everything is shown.").small().color(weak));
            }
            // Right-click on the empty space below the files.
            let rest = ui.allocate_response(ui.available_size().max(egui::vec2(0.0, 40.0)), egui::Sense::click());
            rest.context_menu(|ui| {
                if ui.button("New File…").clicked() {
                    commands.push(Command::NewFile(root.clone()));
                }
                if ui.button("New Folder…").clicked() {
                    commands.push(Command::NewFolder(root.clone()));
                }
                if ui.button(FILE_MANAGER).clicked() {
                    commands.push(Command::Reveal(root.clone()));
                }
            });
        });
    }

    fn search_view(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let ctx = ui.ctx().clone();
        let weak = ui.visuals().weak_text_color();
        let search = &mut self.folders.search;
        let mut run_now = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 34.0).max(80.0);
            let resp = ui.add(TextEdit::singleline(&mut search.query).hint_text("Find in folder").desired_width(width));
            if std::mem::take(&mut search.focus) {
                resp.request_focus();
            }
            if resp.changed() {
                search.running = None;
                search.result = None;
                search.due = Some(ctx.input(|i| i.time) + SEARCH_DELAY);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(SEARCH_DELAY));
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                run_now = true;
            }
            if ui.selectable_label(search.case_sensitive, "Aa").on_hover_text("Match case").clicked() {
                search.case_sensitive = !search.case_sensitive;
                run_now = true;
            }
        });
        if run_now {
            self.folders.search.due = None;
            self.start_search(&ctx);
        }
        let search = &self.folders.search;
        let Some(folder) = &self.folders.folder else { return };

        if search.running.is_some() || search.due.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Searching…").color(weak));
            });
        }
        let Some((query, result)) = &search.result else { return };
        let status = match (result.total, result.files.len()) {
            (0, _) => format!("No results for “{query}”"),
            (n, f) => format!(
                "{n}{} result{} in {f} file{}",
                if result.truncated { "+" } else { "" },
                if n == 1 { "" } else { "s" },
                if f == 1 { "" } else { "s" }
            ),
        };
        ui.label(RichText::new(status).small().color(weak));
        ui.add_space(2.0);

        let text_color = ui.visuals().text_color();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let highlight = ui.visuals().selection.bg_fill;
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            for file in &result.files {
                let label = folder.relative(&file.path);
                let header = RichText::new(format!("{label}  ({})", file.hits.len())).strong();
                egui::CollapsingHeader::new(header)
                    .id_salt(("search-file", &file.path))
                    .default_open(true)
                    .show(ui, |ui| {
                        for hit in &file.hits {
                            let (before, found, after) = workspace::excerpt(hit);
                            let mut job = LayoutJob::default();
                            let plain = TextFormat::simple(font.clone(), text_color);
                            job.append(&before, 0.0, plain.clone());
                            job.append(&found, 0.0, TextFormat { background: highlight, ..plain.clone() });
                            job.append(&after, 0.0, plain);
                            job.wrap.max_rows = 1;
                            let resp = ui
                                .add(egui::Button::new(job).frame(false).truncate())
                                .on_hover_text(format!("Line {}", hit.line + 1));
                            if resp.clicked() {
                                commands.push(Command::OpenHit {
                                    path: file.path.clone(),
                                    line: hit.line,
                                    start: hit.start,
                                    end: hit.end,
                                });
                            }
                        }
                    });
            }
        });
    }

    // -----------------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------------

    pub(super) fn run_folder_command(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::Open(path) => self.open_path(ctx, path),
            Command::OpenHit { path, line, start, end } => {
                self.open_path(ctx, path.clone());
                if self.doc.path.as_deref() == Some(path.as_path()) {
                    if self.settings.view_mode == ViewMode::Preview {
                        self.settings.view_mode = ViewMode::Split;
                    }
                    let from = workspace::char_offset(&self.doc.text, line, start);
                    let to = workspace::char_offset(&self.doc.text, line, end);
                    self.select_in_editor(ctx, from..to, true);
                    self.toast = None; // not "Opened …" for every click
                }
            }
            Command::NewFile(dir) => self.start_naming(NamingKind::NewFile, dir, String::new()),
            Command::NewFolder(dir) => self.start_naming(NamingKind::NewFolder, dir, String::new()),
            Command::Rename(path) => {
                let name = file_name_of(&path);
                self.start_naming(NamingKind::Rename, path, name);
            }
            Command::Delete(path) => self.folders.deleting = Some(path),
            Command::CopyPath(path) => {
                ctx.copy_text(path.display().to_string());
                self.notify(ctx, "Path copied");
            }
            Command::Reveal(path) => {
                if let Err(e) = crate::platform::reveal(&path) {
                    self.notify_error(ctx, e);
                }
            }
        }
    }

    fn start_naming(&mut self, kind: NamingKind, target: PathBuf, name: String) {
        self.folders.naming = Some(Naming { kind, target, name, error: None, focus: true });
    }

    /// Create or rename. Returns an error message to show in the dialog.
    pub(super) fn apply_naming(&mut self, ctx: &egui::Context, kind: NamingKind, target: &Path, name: &str) -> Result<(), String> {
        let name = workspace::valid_name(name)?;
        match kind {
            NamingKind::NewFile => {
                let path = target.join(workspace::document_name(name));
                if path.exists() {
                    return Err(format!("“{}” already exists", file_name_of(&path)));
                }
                std::fs::OpenOptions::new().write(true).create_new(true).open(&path)
                    .map_err(|e| format!("Could not create the file: {e}"))?;
                self.scan_folder(ctx);
                self.open_path(ctx, path);
                self.toast = None;
                ctx.memory_mut(|m| m.request_focus(self.editor_id));
            }
            NamingKind::NewFolder => {
                let path = target.join(name);
                if path.exists() {
                    return Err(format!("“{name}” already exists"));
                }
                std::fs::create_dir(&path).map_err(|e| format!("Could not create the folder: {e}"))?;
                self.scan_folder(ctx);
            }
            NamingKind::Rename => {
                let Some(parent) = target.parent() else { return Ok(()) };
                // A file keeps its extension if none was typed.
                let name = match (target.is_file(), Path::new(name).extension(), target.extension()) {
                    (true, None, Some(ext)) => format!("{name}.{}", ext.to_string_lossy()),
                    _ => name.to_owned(),
                };
                let new = parent.join(&name);
                if new == target {
                    return Ok(());
                }
                let moved = self.paths_for_move(target, &new);
                if let Err(e) = self.prepare_recovery_for_move(&moved) {
                    self.refresh_moved_recovery_copies(ctx);
                    return Err(format!("Could not protect unsaved changes before renaming: {e}"));
                }
                if let Err(e) = rename_without_replacing(target, &new) {
                    self.refresh_moved_recovery_copies(ctx);
                    return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("“{name}” already exists")
                    } else {
                        format!("Could not rename: {e}")
                    });
                }
                self.paths_moved(&moved);
                self.update_links_after_move(ctx, target, &new);
                self.refresh_moved_recovery_copies(ctx);
                self.scan_folder(ctx);
            }
        }
        Ok(())
    }

    pub(super) fn paths_for_move(&self, from: &Path, to: &Path) -> HashMap<PathBuf, PathBuf> {
        let canonical_from = std::fs::canonicalize(from).ok();
        self.tab_docs()
            .filter_map(|doc| doc.path.as_ref())
            .chain(&self.settings.recent_files)
            .chain(&self.closed_files)
            .filter_map(|path| {
                // Check ancestors while the source still exists, preserving the descendant's filename.
                let ancestor = matched_ancestor(path, from, canonical_from.as_deref())?;
                let destination = workspace::moved_path(path, ancestor, to)?;
                Some((path.clone(), destination))
            })
            .collect()
    }

    /// Point open tabs (and the recent files) at the new place of a renamed file or folder.
    fn paths_moved(&mut self, moved: &HashMap<PathBuf, PathBuf>) {
        let update = |doc: &mut crate::document::Document, disk: &mut super::disk::DocDisk| {
            if let Some(new) = doc.path.as_deref().and_then(|p| moved.get(p)) {
                disk.path_moved(doc, new.clone());
            }
        };
        update(&mut self.doc, &mut self.disk.doc);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                update(&mut tab.doc, &mut tab.disk);
            }
        }
        for path in self.settings.recent_files.iter_mut().chain(self.closed_files.iter_mut()) {
            if let Some(new) = moved.get(path) {
                path.clone_from(new);
            }
        }
    }

    /// Move a file or folder to the Recycle Bin, closing the tabs that show it (unless they
    /// have unsaved changes: those stay open, and saving brings the file back).
    pub(super) fn delete_path(&mut self, ctx: &egui::Context, path: &Path) {
        let canonical = std::fs::canonicalize(path).ok();
        let close: Vec<u64> = self
            .tab_docs()
            .zip(self.tabs.iter().map(|t| t.uid))
            .filter(|(d, _)| {
                !d.is_dirty()
                    && d.path
                        .as_deref()
                        .is_some_and(|p| matched_ancestor(p, path, canonical.as_deref()).is_some())
            })
            .map(|(_, uid)| uid)
            .collect();
        if let Err(e) = move_to_trash(path) {
            self.notify_error(ctx, format!("Could not delete “{}”: {e}", file_name_of(path)));
            return;
        }
        let active = self.active_uid();
        let show = (!close.contains(&active)).then_some(active);
        self.close_tabs(ctx, close, show);
        self.notify(ctx, format!("“{}” was moved to the {TRASH}", file_name_of(path)));
        self.scan_folder(ctx);
    }

    // -----------------------------------------------------------------------
    // Dialogs: name, delete, Go to File
    // -----------------------------------------------------------------------

    pub(super) fn folder_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut naming) = self.folders.naming.take() {
            let (title, button) = match naming.kind {
                NamingKind::NewFile => ("New File", "Create"),
                NamingKind::NewFolder => ("New Folder", "Create"),
                NamingKind::Rename => ("Rename", "Rename"),
            };
            let mut done = false;
            let mut apply = false;
            let modal = egui::Modal::new(Id::unique("folder-naming")).frame(dialog_frame(ctx)).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading(title);
                if naming.kind != NamingKind::Rename {
                    let rel = self.folders.folder.as_ref().map(|f| f.relative(&naming.target)).unwrap_or_default();
                    let place = if rel.is_empty() { "In the open folder".to_owned() } else { format!("In {rel}") };
                    ui.label(RichText::new(place).color(ui.visuals().weak_text_color()));
                }
                ui.add_space(4.0);
                let hint = if naming.kind == NamingKind::NewFile { "notes.md" } else { "" };
                let resp = ui.add(TextEdit::singleline(&mut naming.name).hint_text(hint).desired_width(f32::INFINITY));
                if std::mem::take(&mut naming.focus) {
                    resp.request_focus();
                    // Select the name without its extension, ready to type over.
                    if naming.kind == NamingKind::Rename {
                        let stem = Path::new(&naming.name).file_stem().map_or(0, |s| s.to_string_lossy().chars().count());
                        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), resp.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(stem),
                        )));
                        state.store(ui.ctx(), resp.id);
                    }
                }
                if resp.changed() {
                    naming.error = None;
                }
                if let Some(error) = &naming.error {
                    ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.add(egui::Button::new(RichText::new(button).strong())).clicked() || enter {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        done = true;
                    }
                });
            });
            if modal.should_close() {
                done = true;
            }
            if apply {
                match self.apply_naming(ctx, naming.kind, &naming.target.clone(), &naming.name.clone()) {
                    Ok(()) => done = true,
                    Err(e) => {
                        naming.error = Some(e);
                        naming.focus = true;
                    }
                }
            }
            if !done {
                self.folders.naming = Some(naming);
            }
        }

        if let Some(path) = self.folders.deleting.clone() {
            let mut answer = None;
            let modal = egui::Modal::new(Id::unique("folder-delete")).frame(dialog_frame(ctx)).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading(format!("Delete “{}”?", file_name_of(&path)));
                ui.add_space(4.0);
                let what = if path.is_dir() { "The folder and everything in it" } else { "The file" };
                ui.label(format!("{what} will be moved to the {TRASH}."));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Delete").strong())).clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer {
                self.folders.deleting = None;
                if yes {
                    self.delete_path(ctx, &path);
                }
            }
        }

        self.go_to_file_ui(ctx);
    }

    /// Open the "Go to File" box.
    pub(super) fn go_to_file(&mut self) {
        self.folders.go_to = Some(GoToFile::default());
    }

    /// Files to offer in "Go to File": the folder's documents, then recent files elsewhere.
    pub(super) fn go_to_candidates(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let folder = self.folders.folder.as_ref();
        // Recent and open files first (they are what you most likely want).
        let mut recent: Vec<PathBuf> = self.tab_docs().filter_map(|d| d.path.clone()).collect();
        recent.extend(self.settings.recent_files.iter().cloned());
        for path in recent {
            if path.is_file() && seen.insert(path.clone()) {
                let label = match folder {
                    Some(f) if path.starts_with(&f.root) => f.relative(&path),
                    _ => path.display().to_string(),
                };
                out.push((label, path));
            }
        }
        if let Some(f) = folder {
            for path in &f.files {
                if seen.insert(path.clone()) {
                    out.push((f.relative(path), path.clone()));
                }
            }
        }
        out
    }

    fn go_to_file_ui(&mut self, ctx: &egui::Context) {
        let Some(mut go) = self.folders.go_to.take() else { return };
        if go.for_query.as_deref() != Some(go.query.as_str()) {
            let candidates = self.go_to_candidates();
            go.matches = workspace::best_matches(&go.query, &candidates, 60).into_iter().cloned().collect();
            go.for_query = Some(go.query.clone());
            go.selected = 0;
        }
        // Keys for the list, taken before the text box sees them.
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        let count = go.matches.len();
        if count > 0 {
            if up {
                go.selected = (go.selected + count - 1) % count;
            }
            if down {
                go.selected = (go.selected + 1) % count;
            }
        }
        let mut open = enter.then(|| go.matches.get(go.selected).map(|(_, p)| p.clone())).flatten();
        let mut close = escape || open.is_some();

        let weak = ctx.global_style().visuals.weak_text_color();
        let modal = egui::Modal::new(Id::unique("go-to-file")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(520.0);
            let resp = ui.add(
                TextEdit::singleline(&mut go.query)
                    .hint_text("Go to file: type part of its name")
                    .desired_width(f32::INFINITY),
            );
            resp.request_focus();
            ui.add_space(4.0);
            if go.matches.is_empty() {
                let text = if self.folders.folder.is_none() && self.settings.recent_files.is_empty() {
                    "Open a folder (File › Open Folder…) to find its files here."
                } else {
                    "No matching files"
                };
                ui.label(RichText::new(text).color(weak));
            }
            ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                for (i, (label, path)) in go.matches.iter().enumerate() {
                    let (dir, name) = match label.rsplit_once(['/', '\\']) {
                        Some((dir, name)) => (dir, name),
                        None => ("", label.as_str()),
                    };
                    let selected = i == go.selected;
                    let mut job = LayoutJob::default();
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    job.append(name, 0.0, TextFormat::simple(font.clone(), ui.visuals().strong_text_color()));
                    if !dir.is_empty() {
                        job.append(&format!("   {dir}"), 0.0, TextFormat::simple(font, weak));
                    }
                    let resp = ui.add(egui::Button::selectable(selected, job).truncate());
                    if selected && (up || down) {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        open = Some(path.clone());
                        close = true;
                    }
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("⏶⏷ to choose · Enter to open · Esc to close").small().color(weak));
        });
        if modal.should_close() {
            close = true;
        }
        if let Some(path) = open {
            self.open_path(ctx, path);
            self.toast = None;
        }
        if !close {
            self.folders.go_to = Some(go);
        }
    }
}

#[cfg(windows)]
const TRASH: &str = "Recycle Bin";
#[cfg(not(windows))]
const TRASH: &str = "Trash";

/// Draw the folder tree. Clicking a file opens it; right-click for more.
fn tree_ui(ui: &mut Ui, nodes: &[Node], active: Option<&Path>, open: &[PathBuf], commands: &mut Vec<Command>) {
    for node in nodes {
        match &node.children {
            Some(children) => {
                // Folders holding the active file start expanded.
                let holds_active = active.is_some_and(|a| a.starts_with(&node.path));
                let resp = egui::CollapsingHeader::new(&node.name)
                    .id_salt(("folder-node", &node.path))
                    .default_open(holds_active)
                    .show(ui, |ui| tree_ui(ui, children, active, open, commands));
                resp.header_response.context_menu(|ui| {
                    if ui.button("New File…").clicked() {
                        commands.push(Command::NewFile(node.path.clone()));
                    }
                    if ui.button("New Folder…").clicked() {
                        commands.push(Command::NewFolder(node.path.clone()));
                    }
                    ui.separator();
                    item_menu(ui, &node.path, commands);
                });
            }
            None => {
                let is_active = active == Some(node.path.as_path());
                let is_open = open.contains(&node.path);
                let mut text = RichText::new(&node.name);
                if is_open {
                    text = text.color(ui.visuals().strong_text_color());
                }
                let resp = ui.add(egui::Button::selectable(is_active, text).truncate());
                if resp.clicked() {
                    commands.push(Command::Open(node.path.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        commands.push(Command::Open(node.path.clone()));
                    }
                    ui.separator();
                    item_menu(ui, &node.path, commands);
                });
            }
        }
    }
}

/// Rename, delete, copy path, show in the file manager.
fn item_menu(ui: &mut Ui, path: &Path, commands: &mut Vec<Command>) {
    if ui.button("Rename…").clicked() {
        commands.push(Command::Rename(path.to_path_buf()));
    }
    if ui.button("Delete…").clicked() {
        commands.push(Command::Delete(path.to_path_buf()));
    }
    ui.separator();
    if ui.button("Copy Path").clicked() {
        commands.push(Command::CopyPath(path.to_path_buf()));
    }
    if ui.button(FILE_MANAGER).clicked() {
        commands.push(Command::Reveal(path.to_path_buf()));
    }
}


fn matched_ancestor<'a>(path: &'a Path, target: &'a Path, canonical_target: Option<&Path>) -> Option<&'a Path> {
    if path.starts_with(target) {
        return Some(target);
    }
    let canonical_target = canonical_target?;
    path.ancestors().find(|ancestor| std::fs::canonicalize(ancestor).ok().as_deref() == Some(canonical_target))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn rename_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::PCWSTR;

    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let mut path: Vec<_> = std::path::absolute(path)?.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        path.push(0);
        Ok(path)
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: Both pointers refer to live, NUL-terminated UTF-16 path buffers.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rename_without_replacing(_from: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// Move to the Recycle Bin / Trash. Tests delete for real, so they don't fill the user's bin.
#[cfg(not(test))]
fn move_to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

#[cfg(test)]
fn move_to_trash(path: &Path) -> Result<(), String> {
    if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }.map_err(|e| e.to_string())
}

#[cfg(test)]
#[test]
fn rename_without_replacing_preserves_an_occupied_destination() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from.md");
    let to = dir.path().join("to.md");
    std::fs::write(&from, "source").unwrap();
    std::fs::write(&to, "destination").unwrap();

    assert_eq!(rename_without_replacing(&from, &to).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&from).unwrap(), "source");
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "destination");
    std::fs::remove_file(&to).unwrap();
    rename_without_replacing(&from, &to).unwrap();
    assert!(!from.exists());
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "source");
}

#[test]
fn folder_search_ignores_results_for_an_old_query_case_or_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let settings = crate::settings::Settings {
        folder: Some(root.clone()),
        show_folder: false,
        seen_welcome: true,
        ..Default::default()
    };
    let mut app = DotMdPadApp::with_options(&cc, Vec::new(), settings, None);
    app.folders.search.query = "current".into();

    for (job_root, query, case_sensitive, accepted) in [
        (root.clone(), "old", false, false),
        (root.clone(), "current", true, false),
        (root.join("old"), "current", false, false),
        (root, "current", false, true),
    ] {
        let (sender, receiver) = channel();
        sender.send(SearchResult::default()).unwrap();
        app.folders.search.running = Some(SearchJob {
            root: job_root,
            query: query.into(),
            case_sensitive,
            receiver,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        app.folder_tick(&ctx);
        assert_eq!(app.folders.search.result.is_some(), accepted);
    }
}
