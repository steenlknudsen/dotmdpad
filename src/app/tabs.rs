//! Tabs: several documents open at once.
//!
//! The active tab's document lives in [`DotMdPadApp::doc`], so most of the app simply works
//! on "the document". The other tabs are parked in [`DotMdPadApp::tabs`]; the active tab's
//! slot there holds a placeholder until another tab is activated ([`DotMdPadApp::park`] and
//! [`DotMdPadApp::unpark`] move the state in and out). Cursor, undo history and scroll
//! positions live in egui's memory under per-tab ids, so they come back by themselves.

use std::ops::Range;

use egui::{Id, RichText, ScrollArea, Ui};
use egui_commonmark::CommonMarkCache;

use super::{Action, DotMdPadApp, IS_WEB, Pending, ScrollSync};
use crate::document::Document;

/// A document open in a tab.
pub(super) struct Tab {
    /// Identifies the tab for its whole life (editor ids, recovery copies).
    pub uid: u64,
    /// The document (a placeholder while this is the active tab, see the module docs).
    pub doc: Document,
    pub selection: Range<usize>,
    pub scroll_to_cursor: bool,
    pub highlight_cache: crate::highlight::Cache,
    /// Scroll positions and where the preview's blocks are.
    pub sync: ScrollSync,
    pub md_cache: CommonMarkCache,
    #[cfg(not(target_arch = "wasm32"))]
    pub disk: super::disk::DocDisk,
}

impl Tab {
    pub fn new(uid: u64) -> Self {
        Self {
            uid,
            doc: Document::default(),
            selection: 0..0,
            scroll_to_cursor: false,
            highlight_cache: crate::highlight::Cache::default(),
            sync: ScrollSync::default(),
            md_cache: CommonMarkCache::default(),
            #[cfg(not(target_arch = "wasm32"))]
            disk: Default::default(),
        }
    }
}

/// The editor widget id of a tab: its cursor and undo history are stored under it.
pub(super) fn editor_id(uid: u64) -> Id {
    Id::unique(("dotmdpad-editor", uid))
}

impl DotMdPadApp {
    /// Move the active document's state into its tab slot.
    pub(super) fn park(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.doc = std::mem::take(&mut self.doc);
        tab.selection = self.selection.clone();
        tab.scroll_to_cursor = std::mem::take(&mut self.scroll_to_cursor);
        tab.highlight_cache = std::mem::take(&mut self.highlight_cache);
        tab.sync = std::mem::take(&mut self.sync);
        tab.md_cache = std::mem::take(&mut self.md_cache);
        #[cfg(not(target_arch = "wasm32"))]
        {
            tab.disk = std::mem::take(&mut self.disk.doc);
        }
    }

    /// Make the tab at `self.active` the live document.
    pub(super) fn unpark(&mut self) {
        let tab = &mut self.tabs[self.active];
        self.doc = std::mem::take(&mut tab.doc);
        self.selection = tab.selection.clone();
        self.scroll_to_cursor = std::mem::take(&mut tab.scroll_to_cursor);
        self.highlight_cache = std::mem::take(&mut tab.highlight_cache);
        self.sync = std::mem::take(&mut tab.sync);
        self.md_cache = std::mem::take(&mut tab.md_cache);
        self.editor_id = editor_id(tab.uid);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.disk.doc = std::mem::take(&mut tab.disk);
        }
    }

    pub(super) fn active_uid(&self) -> u64 {
        self.tabs[self.active].uid
    }

    /// All open documents in tab order (the active one included).
    pub(super) fn tab_docs(&self) -> impl Iterator<Item = &Document> {
        self.tabs.iter().enumerate().map(|(i, t)| if i == self.active { &self.doc } else { &t.doc })
    }

    /// Show tab `index`.
    pub(super) fn activate(&mut self, ctx: &egui::Context, index: usize) {
        if index == self.active || index >= self.tabs.len() {
            return;
        }
        self.park();
        self.active = index;
        self.unpark();
        self.after_switch(ctx);
    }

    /// Show the next (`step` = 1) or previous (`step` = -1) tab, wrapping around.
    pub(super) fn cycle_tabs(&mut self, ctx: &egui::Context, step: isize) {
        let n = self.tabs.len() as isize;
        let next = (self.active as isize + step).rem_euclid(n) as usize;
        self.activate(ctx, next);
    }

    /// Reset per-document caches after another tab became active.
    fn after_switch(&mut self, ctx: &egui::Context) {
        self.outline.0 = u64::MAX;
        self.stats.0 = u64::MAX;
        self.find.key = None;
        self.find.current = None;
        self.last_autoformat = None;
        self.undo_cache = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending_image = None;
            self.link_picker = None;
        }
        if self.settings.view_mode.shows_editor() {
            ctx.memory_mut(|m| m.request_focus(self.editor_id));
        }
    }

    /// Is the active tab an empty, unchanged new document (which can be reused)?
    pub(super) fn active_is_blank(&self) -> bool {
        self.doc.path.is_none() && self.doc.text.is_empty() && !self.doc.is_dirty()
    }

    /// Open `doc` in a new tab after the current one, or in the current tab if that is an
    /// empty, unchanged new document.
    pub(super) fn open_in_tab(&mut self, ctx: &egui::Context, doc: Document) {
        if !self.active_is_blank() {
            self.next_uid += 1;
            let uid = self.next_uid;
            self.park();
            self.active += 1;
            self.tabs.insert(self.active, Tab::new(uid));
            self.unpark();
            self.after_switch(ctx);
        }
        self.load(ctx, doc);
    }

    /// The tab showing `path`, if any.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn tab_with_path(&self, path: &std::path::Path) -> Option<usize> {
        let canonical = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let wanted = canonical(path);
        self.tab_docs().position(|d| d.path.as_deref().is_some_and(|p| p == path || canonical(p) == wanted))
    }

    /// Move tab `from` to position `to` (the active tab stays active).
    pub(super) fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
    }

    /// Close these tabs (by uid), one after another. Each tab with unsaved changes is shown and
    /// asked about first; "Cancel" stops closing the rest. Afterwards `then_show` is shown, if
    /// it is still open.
    pub(super) fn close_tabs(&mut self, ctx: &egui::Context, uids: Vec<u64>, then_show: Option<u64>) {
        // Superseding a quit prompt must not leave stale discarded-tab ids behind.
        self.quit_discarded.clear();
        self.pending = None;
        self.close_queue = uids;
        self.close_then_show = then_show;
        self.continue_closing(ctx);
    }

    /// Close the next tabs in the queue until one needs a question, or the queue is empty.
    pub(super) fn continue_closing(&mut self, ctx: &egui::Context) {
        while let Some(&uid) = self.close_queue.first() {
            let Some(index) = self.tabs.iter().position(|t| t.uid == uid) else {
                self.close_queue.remove(0); // already closed
                continue;
            };
            self.activate(ctx, index);
            if self.doc.is_dirty() {
                self.pending = Some(Pending { uid, action: Action::CloseTab });
                return;
            }
            self.close_queue.remove(0);
            self.remove_active_tab(ctx);
        }
        if let Some(uid) = self.close_then_show.take()
            && let Some(index) = self.tabs.iter().position(|t| t.uid == uid)
        {
            self.activate(ctx, index);
        }
    }

    /// Close tab `index`, asking first if it has unsaved changes.
    pub(super) fn close_tab(&mut self, ctx: &egui::Context, index: usize) {
        let uid = self.tabs[index].uid;
        let back_to = (index != self.active).then(|| self.active_uid());
        self.close_tabs(ctx, vec![uid], back_to);
    }

    /// Reopen the most recently closed file that isn't open (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn reopen_closed_tab(&mut self, ctx: &egui::Context) {
        while let Some(path) = self.closed_files.pop() {
            if path.is_file() && self.tab_with_path(&path).is_none() {
                self.open_path(ctx, path);
                return;
            }
        }
        self.notify(ctx, "No closed tabs to reopen");
    }

    /// Close the active tab without asking. The last tab is replaced by an empty document.
    pub(super) fn remove_active_tab(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.disk.forget(self.active_uid());
            if let Some(path) = self.doc.path.clone() {
                self.closed_files.retain(|p| p != &path);
                self.closed_files.push(path);
                if self.closed_files.len() > 20 {
                    self.closed_files.remove(0);
                }
            }
        }
        if self.tabs.len() == 1 {
            self.load(ctx, Document::default());
            return;
        }
        self.tabs.remove(self.active);
        self.active = self.active.min(self.tabs.len() - 1);
        self.unpark();
        self.fix_pair();
        self.after_switch(ctx);
    }

    /// The strip of tabs below the toolbar: click to show, drag to reorder, middle-click or `×`
    /// to close, right-click for more.
    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut command = None;
        let mut dragging: Option<(usize, egui::Pos2)> = None;
        // A tab dragged down into the window, or out of it, opens beside the current one.
        let bar_bottom = ui.max_rect().bottom();
        let active_before = self.active_uid();
        let mut drag_event: Option<(u64, bool, bool)> = None; // (uid, started, stopped)
        let mut rects: Vec<egui::Rect> = Vec::new();
        let unsaved = egui::Color32::from_rgb(0xD9, 0x8C, 0x1F);
        let weak = ui.visuals().weak_text_color();
        let count = self.tabs.len();
        let can_reopen = !self.closed_files.is_empty();
        ScrollArea::horizontal().id_salt("tab-bar").auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let docs: Vec<(u64, String, bool, Option<std::path::PathBuf>)> = self
                    .tab_docs()
                    .zip(&self.tabs)
                    .map(|(d, t)| (t.uid, d.name.clone(), d.is_dirty(), d.path.clone()))
                    .collect();
                for (i, (uid, name, dirty, path)) in docs.into_iter().enumerate() {
                    // Ids that follow the tab (not its position), so dragging survives reordering.
                    let rect = ui
                        .push_id(uid, |ui| {
                            ui.horizontal(|ui| {
                                let active = i == self.active;
                                let text = if active { RichText::new(&name).strong() } else { RichText::new(&name) };
                                let tab = ui.add(
                                    egui::Button::selectable(active, text)
                                        .min_size(egui::vec2(0.0, 0.0))
                                        .sense(egui::Sense::click_and_drag()),
                                );
                                if tab.clicked() || tab.drag_started() {
                                    command = Some(TabCommand::Show(i));
                                }
                                if tab.middle_clicked() {
                                    command = Some(TabCommand::Close(i));
                                }
                                if tab.drag_started() || tab.dragged() || tab.drag_stopped() {
                                    drag_event = Some((uid, tab.drag_started(), tab.drag_stopped()));
                                }
                                if tab.dragged()
                                    && let Some(pos) = ctx.pointer_interact_pos()
                                {
                                    dragging = Some((i, pos));
                                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                }
                                let where_ = path.as_ref().map_or_else(|| "Not saved yet".to_owned(), |p| p.display().to_string());
                                let tab = tab.on_hover_text(if dirty { format!("{where_}\nUnsaved changes") } else { where_ });
                                tab.context_menu(|ui| {
                                    if let Some(c) = tab_menu(ui, i, count, path.as_deref(), can_reopen) {
                                        command = Some(c);
                                    }
                                });
                                // The close button doubles as the unsaved-changes marker, like most editors.
                                let (glyph, color) = if dirty { ("⏺", unsaved) } else { ("×", weak) };
                                let close = egui::Button::new(RichText::new(glyph).color(color)).frame(false);
                                if ui.add(close).on_hover_text("Close tab").clicked() {
                                    command = Some(TabCommand::Close(i));
                                }
                            })
                            .response
                            .rect
                        })
                        .inner;
                    rects.push(rect);
                    ui.add_space(6.0);
                }
                let new_hint = if IS_WEB { "New tab" } else { "New tab (Ctrl+T)" };
                if ui.add(egui::Button::new("+").frame(false)).on_hover_text(new_hint).clicked() {
                    command = Some(TabCommand::New);
                }
            });
        });

        if let Some((uid, started, stopped)) = drag_event {
            if started {
                self.tab_drag = None;
            }
            if stopped {
                self.tab_drag_end(&ctx, bar_bottom);
            } else {
                self.tab_drag_update(&ctx, uid, active_before, bar_bottom);
            }
        }
        // Dragging a tab past the middle of its neighbour swaps them (along the tab bar).
        if let Some((i, pos)) = dragging.filter(|(_, pos)| pos.y < bar_bottom + 20.0) {
            if i > 0 && pos.x < rects[i - 1].center().x {
                self.move_tab(i, i - 1);
            } else if i + 1 < rects.len() && pos.x > rects[i + 1].center().x {
                self.move_tab(i, i + 1);
            }
        }
        if let Some(command) = command {
            self.run_tab_command(&ctx, command);
        }
    }

    pub(super) fn run_tab_command(&mut self, ctx: &egui::Context, command: TabCommand) {
        let uids = |range: std::ops::Range<usize>, tabs: &[Tab]| tabs[range].iter().map(|t| t.uid).collect::<Vec<_>>();
        match command {
            TabCommand::Show(i) => self.activate(ctx, i),
            TabCommand::Beside(i) => self.open_beside(ctx, i, super::pair::Drop::Right, None),
            TabCommand::NewWindow(i) => self.open_beside(ctx, i, super::pair::Drop::Window, None),
            TabCommand::Close(i) => self.close_tab(ctx, i),
            TabCommand::CloseOthers(i) => {
                let keep = self.tabs[i].uid;
                let others = self.tabs.iter().map(|t| t.uid).filter(|&u| u != keep).collect();
                self.close_tabs(ctx, others, Some(keep));
            }
            TabCommand::CloseToTheRight(i) => {
                let right = uids(i + 1..self.tabs.len(), &self.tabs);
                self.close_tabs(ctx, right, Some(self.tabs[i].uid));
            }
            TabCommand::CloseAll => {
                let all = uids(0..self.tabs.len(), &self.tabs);
                self.close_tabs(ctx, all, None);
            }
            TabCommand::CopyPath(path) => {
                ctx.copy_text(path.display().to_string());
                self.notify(ctx, "Path copied");
            }
            #[cfg(not(target_arch = "wasm32"))]
            TabCommand::Reveal(path) => {
                if let Err(e) = crate::platform::reveal(&path) {
                    self.notify_error(ctx, e);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TabCommand::Reopen => self.reopen_closed_tab(ctx),
            TabCommand::New => self.request(ctx, Action::New),
        }
    }
}

/// What the tab bar asked for.
pub(super) enum TabCommand {
    Show(usize),
    /// Show it next to the current document.
    Beside(usize),
    /// Show it in a window of its own (next to the current document).
    NewWindow(usize),
    Close(usize),
    CloseOthers(usize),
    CloseToTheRight(usize),
    CloseAll,
    CopyPath(std::path::PathBuf),
    #[cfg(not(target_arch = "wasm32"))]
    Reveal(std::path::PathBuf),
    #[cfg(not(target_arch = "wasm32"))]
    Reopen,
    New,
}

/// The name of the system file manager, for "Show in …".
#[cfg(not(target_arch = "wasm32"))]
pub(super) const FILE_MANAGER: &str = if cfg!(windows) {
    "Show in Explorer"
} else if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Open Containing Folder"
};

/// The right-click menu of tab `i` (of `count`).
fn tab_menu(ui: &mut Ui, i: usize, count: usize, path: Option<&std::path::Path>, can_reopen: bool) -> Option<TabCommand> {
    let mut command = None;
    let tip = "Show two documents at once (or drag the tab down into the window, or out of it)";
    if ui.add_enabled(count > 1, egui::Button::new("Open to the Side")).on_hover_text(tip).clicked() {
        command = Some(TabCommand::Beside(i));
    }
    if ui.add_enabled(count > 1, egui::Button::new("Open in New Window")).on_hover_text(tip).clicked() {
        command = Some(TabCommand::NewWindow(i));
    }
    ui.separator();
    if ui.button("Close").clicked() {
        command = Some(TabCommand::Close(i));
    }
    if ui.add_enabled(count > 1, egui::Button::new("Close Others")).clicked() {
        command = Some(TabCommand::CloseOthers(i));
    }
    if ui.add_enabled(i + 1 < count, egui::Button::new("Close Tabs to the Right")).clicked() {
        command = Some(TabCommand::CloseToTheRight(i));
    }
    if ui.button("Close All").clicked() {
        command = Some(TabCommand::CloseAll);
    }
    if let Some(path) = path {
        ui.separator();
        if ui.button("Copy Path").clicked() {
            command = Some(TabCommand::CopyPath(path.to_path_buf()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if ui.button(FILE_MANAGER).clicked() {
            command = Some(TabCommand::Reveal(path.to_path_buf()));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        ui.separator();
        if ui.add_enabled(can_reopen, egui::Button::new("Reopen Closed Tab")).clicked() {
            command = Some(TabCommand::Reopen);
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = can_reopen;
    command
}

impl DotMdPadApp {
    /// For tests and menus: is there a closed tab to reopen?
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn can_reopen_tab(&self) -> bool {
        !self.closed_files.is_empty()
    }
}
