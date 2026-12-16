//! The dotMDpad application: state, actions and the user interface.

use std::ops::Range;
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    Align, Color32, FontId, Id, Key, KeyboardShortcut, Layout, Modifiers, RichText, ScrollArea, TextEdit, TextStyle,
    Ui, ViewportCommand, vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::document::{Document, Stats};
use crate::editing::{self, LineKind};
use crate::export::{self, PageOptions};
use crate::platform::{self, Msg};
use crate::settings::{MAX_FONT, MIN_FONT, PaperSize, Settings, ThemeChoice, ViewMode};
use crate::{autoformat, find, highlight, outline, samples};

#[cfg(not(target_arch = "wasm32"))]
mod disk;
#[cfg(not(target_arch = "wasm32"))]
mod folder;
#[cfg(not(target_arch = "wasm32"))]
mod spelling;
#[cfg(not(target_arch = "wasm32"))]
mod history_view;
#[cfg(not(target_arch = "wasm32"))]
mod note_links;
#[cfg(windows)]
mod install_ui;
#[cfg(windows)]
mod print_preview;
mod tabs;
mod pair;
mod undock;
/// App-level tests: real app flows on real files, without a window.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod flows;

// ---------------------------------------------------------------------------
// Keyboard shortcuts (COMMAND = Ctrl on Windows/Linux, ⌘ on macOS)
// ---------------------------------------------------------------------------

const fn cmd(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND, key)
}
const fn cmd_shift(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), key)
}

const SC_NEW: KeyboardShortcut = cmd(Key::N);
const SC_OPEN: KeyboardShortcut = cmd(Key::O);
const SC_SAVE: KeyboardShortcut = cmd(Key::S);
const SC_SAVE_AS: KeyboardShortcut = cmd_shift(Key::S);
const SC_PRINT: KeyboardShortcut = cmd(Key::P);
#[cfg(windows)]
const SC_PRINT_PREVIEW: KeyboardShortcut = cmd_shift(Key::P);
const SC_FIND: KeyboardShortcut = cmd(Key::F);
// Cmd+H hides the app on macOS, so use Cmd+Option+F there (like most Mac editors).
#[cfg(target_os = "macos")]
const SC_REPLACE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::F);
#[cfg(not(target_os = "macos"))]
const SC_REPLACE: KeyboardShortcut = cmd(Key::H);
const SC_BOLD: KeyboardShortcut = cmd(Key::B);
const SC_ITALIC: KeyboardShortcut = cmd(Key::I);
const SC_LINK: KeyboardShortcut = cmd(Key::K);
const SC_CODE: KeyboardShortcut = cmd(Key::E);
const SC_EDITOR: KeyboardShortcut = cmd(Key::Num1);
const SC_SPLIT: KeyboardShortcut = cmd(Key::Num2);
const SC_PREVIEW: KeyboardShortcut = cmd(Key::Num3);
const SC_OUTLINE: KeyboardShortcut = cmd_shift(Key::O);
const SC_QUIT: KeyboardShortcut = cmd(Key::Q);
const SC_AUTOFORMAT: KeyboardShortcut = cmd_shift(Key::F);
const SC_FONT_UP: KeyboardShortcut = cmd_shift(Key::Plus);
const SC_FONT_DOWN: KeyboardShortcut = cmd_shift(Key::Minus);
const SC_NEW_TAB: KeyboardShortcut = cmd(Key::T);
#[cfg(not(target_arch = "wasm32"))]
const SC_REOPEN_TAB: KeyboardShortcut = cmd_shift(Key::T);
const SC_CLOSE_TAB: KeyboardShortcut = cmd(Key::W);
#[cfg(not(target_arch = "wasm32"))]
const SC_COPY_FORMATTED: KeyboardShortcut = cmd_shift(Key::C);
#[cfg(not(target_arch = "wasm32"))]
const SC_PASTE_PLAIN: KeyboardShortcut = cmd_shift(Key::V);
#[cfg(not(target_arch = "wasm32"))]
const SC_GO_TO_FILE: KeyboardShortcut = cmd_shift(Key::N);
#[cfg(not(target_arch = "wasm32"))]
const SC_FOLDER: KeyboardShortcut = KeyboardShortcut::new(Modifiers::ALT, Key::Num1);
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos")))]
const SC_FIND_IN_FOLDER: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::ALT), Key::F);
#[cfg(target_os = "macos")]
const SC_FIND_IN_FOLDER: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::MAC_CMD.plus(Modifiers::ALT).plus(Modifiers::SHIFT), Key::F);
#[cfg(not(target_arch = "wasm32"))]
const SC_NEXT_MISTAKE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F7);
#[cfg(not(target_arch = "wasm32"))]
const COPY_FORMATTED_HINT: &str = "Copy the selection (or the whole document) with its formatting: headings, bold, \
                                   lists, tables and links come along when you paste into Outlook, Teams or Word";
// Ctrl+Tab switches tabs on every platform (also on macOS, like browsers).
const SC_NEXT_TAB: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Tab);
const SC_PREV_TAB: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::Tab);
const SC_NEXT_TAB_ALT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::PageDown);
const SC_PREV_TAB_ALT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::PageUp);

const IS_WEB: bool = cfg!(target_arch = "wasm32");
const AUTO_SAVE_HINT: &str = "Save changes to the file automatically, shortly after you stop typing \
                              (documents that have a file). Unsaved work is always kept safe if \
                              dotMDpad closes unexpectedly.";
const PREVIEW_MAX_WIDTH: f32 = 860.0;
const EDITOR_MAX_WIDTH: f32 = 960.0;
/// Corner radius of the editor, preview and find bar panes.
const PANE_RADIUS: u8 = 10;

/// Formatting commands available from the toolbar, menus and shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Image,
    Heading(usize),
    Bullet,
    Numbered,
    Task,
    Quote,
    CodeBlock,
    Table,
    Rule,
}

/// Document actions. Closing a tab and quitting may need a "save changes?" question first.
#[derive(Debug, Clone)]
enum Action {
    New,
    Open,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    OpenPath(std::path::PathBuf),
    OpenDropped(egui::DroppedFileHandle),
    OpenWelcome,
    /// Close the active tab.
    CloseTab,
    Quit,
}

/// Answers to the "save changes?" question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnsavedChoice {
    Save,
    DontSave,
    Cancel,
}

#[derive(Clone)]
struct Pending {
    /// The tab the "Save changes?" question is asking about.
    uid: u64,
    action: Action,
}

#[derive(Default)]
struct FindState {
    open: bool,
    show_replace: bool,
    query: String,
    replacement: String,
    case_sensitive: bool,
    focus_query: bool,
    current: Option<usize>,
    /// (revision, query, case) the cached matches were computed for.
    key: Option<(u64, String, bool)>,
    matches: Vec<Range<usize>>,
}

#[derive(Default, Clone, Copy)]
struct ScrollMetrics {
    offset: f32,
    max: f32,
}

#[derive(PartialEq)]
struct PlacedKey {
    revision: u64,
    width_bits: u32,
    compact_ui: bool,
    font_size_bits: u32,
    dark: bool,
    ppp_bits: u32,
    image_base: Option<String>,
}

#[derive(Default)]
struct ScrollSync {
    last: Option<(f32, f32)>,
    skip_detect: bool,
    drive_editor: Option<f32>,
    drive_preview: Option<f32>,
    preview: ScrollMetrics,
    /// The preview's blocks for a document revision, and its link definitions.
    blocks: Option<(u64, Vec<crate::preview_map::Block>, String)>,
    /// Where the blocks were drawn last time.
    placed: Vec<crate::preview_map::Placed>,
    /// Layout parameters for which `placed` holds measured block heights.
    placed_key: Option<PlacedKey>,
    /// The preview's visible area on screen.
    preview_rect: Option<egui::Rect>,
    /// The editor's text layout, and where it starts in the editor's scrolled content.
    editor_layout: Option<(std::sync::Arc<egui::Galley>, f32)>,
    /// Character index of the start of each line, for a document revision.
    line_starts: Option<(u64, Vec<usize>)>,
}

/// What a generated HTML page is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageKind {
    Print,
    Pdf,
    Html,
}

struct Toast {
    text: String,
    error: bool,
    until: f64,
    /// Optional button shown next to the message (label, action).
    action: Option<(&'static str, ToastAction)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastAction {
    RevertAutoformat,
    /// Save the new document, then add the image that was pasted or dropped.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    SaveForImage,
    /// Throw away work recovered from a session that ended without saving.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    DiscardRecovered,
    /// Show the "Install on This PC" dialog.
    #[cfg(windows)]
    Install,
}

/// Remembers the last auto-format so it can be reverted from the notification.
struct AutoformatUndo {
    /// Character index where the formatted text starts.
    start: usize,
    formatted: String,
    raw: String,
}

pub struct DotMdPadApp {
    /// The active tab's document (see `tabs.rs`).
    doc: Document,
    /// All tabs, in order. The active tab's slot holds a placeholder while it is active.
    tabs: Vec<tabs::Tab>,
    active: usize,
    next_uid: u64,
    /// Tabs whose changes the user chose not to save while quitting.
    quit_discarded: Vec<u64>,
    /// Tabs still to close (Close Others/All/to the Right), in order.
    close_queue: Vec<u64>,
    /// The tab to show once `close_queue` is done.
    close_then_show: Option<u64>,
    /// Recently closed files, for "Reopen Closed Tab" (most recent last).
    closed_files: Vec<std::path::PathBuf>,
    settings: Settings,
    md_cache: CommonMarkCache,
    help_cache: CommonMarkCache,
    highlight_cache: highlight::Cache,

    editor_id: Id,
    find_id: Id,
    /// Last known selection in the editor (character indices).
    selection: Range<usize>,
    scroll_to_cursor: bool,

    find: FindState,
    sync: ScrollSync,
    /// The editor or preview shown in a window of its own.
    undocked: Option<undock::Pane>,
    /// Two documents at once (side by side, or the second in its own window).
    pair: Option<pair::Pair>,
    /// A tab being dragged (to open it beside the current document).
    tab_drag: Option<pair::TabDrag>,
    /// Drawing the document that isn't being worked on (see `pair.rs`).
    showing_other: bool,
    /// A pane's title bar being dragged (to undock or dock it).
    bar_drag: Option<undock::BarDrag>,
    /// Where to open the undocked window (where its pane was dropped).
    undock_position: Option<egui::Pos2>,
    /// The panes' title bars this frame (for tests).
    pane_headers: Vec<(undock::Pane, egui::Rect)>,
    outline: (u64, Vec<outline::Heading>),
    stats: (u64, Stats),

    pending: Option<Pending>,
    allow_close: bool,
    show_cheatsheet: bool,
    show_about: bool,
    rename: Option<String>,
    toast: Option<Toast>,
    last_autoformat: Option<AutoformatUndo>,
    undo_cache: Option<(u64, Id, u64, (bool, bool))>,
    last_title: String,
    /// A PDF is being rendered on a background thread.
    #[cfg(not(target_arch = "wasm32"))]
    pdf_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// A document is being sent to the printer on a background thread (Windows).
    #[cfg(windows)]
    print_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Desktop: crash recovery, auto-save and watching the file for outside changes.
    #[cfg(not(target_arch = "wasm32"))]
    disk: disk::DiskState,
    /// An image waiting for the new document to be saved, so it can be stored next to it.
    #[cfg(not(target_arch = "wasm32"))]
    pending_image: Option<disk::NewImage>,
    #[cfg(windows)]
    preview: Option<print_preview::PrintPreview>,
    /// Bumped to cancel a preview that is still being rendered.
    #[cfg(windows)]
    preview_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Set when this is the running instance that other launches hand their files to.
    #[cfg(not(target_arch = "wasm32"))]
    instance: Option<crate::single_instance::Primary>,
    #[cfg(not(target_arch = "wasm32"))]
    history_view: Option<history_view::HistoryView>,
    #[cfg(windows)]
    install_dialog: Option<install_ui::InstallDialog>,
    /// For "Copy Formatted" (created on first use).
    #[cfg(not(target_arch = "wasm32"))]
    clipboard: Option<arboard::Clipboard>,
    /// The folder sidebar, Go to File and Find in Folder.
    #[cfg(not(target_arch = "wasm32"))]
    folders: folder::FolderState,
    #[cfg(not(target_arch = "wasm32"))]
    spelling: spelling::Spelling,
    /// The `[[` list of notes to link to.
    #[cfg(not(target_arch = "wasm32"))]
    link_picker: Option<note_links::LinkPicker>,
    #[cfg(not(target_arch = "wasm32"))]
    backlinks: note_links::Backlinks,
    /// A non-document local file waiting for user confirmation before opening externally.
    #[cfg(not(target_arch = "wasm32"))]
    pending_open_file: Option<std::path::PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    pending_editor_link: Option<(Option<std::path::PathBuf>, String)>,
    /// Files received from another instance while a modal dialog was open.
    #[cfg(not(target_arch = "wasm32"))]
    deferred_open_files: Vec<std::path::PathBuf>,

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

/// egui's own fonts lack many everyday symbols (arrows, maths, box drawing…), which would show
/// as empty boxes in documents. Use the system's symbol fonts for those (desktop).
#[cfg(not(target_arch = "wasm32"))]
fn add_fallback_fonts(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        r"C:\Windows\Fonts\seguisym.ttf", // Segoe UI Symbol
        r"C:\Windows\Fonts\segoeui.ttf",
        "/System/Library/Fonts/Apple Symbols.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ];
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    for (i, path) in CANDIDATES.iter().enumerate() {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            .into_iter()
            .map(|family| InsertFontFamily { family, priority: FontPriority::Lowest })
            .collect();
        ctx.add_font(FontInsert::new(&format!("system-fallback-{i}"), egui::FontData::from_owned(bytes), families));
    }
}

/// Apply dotMDpad's look. `compact` tightens heights and padding throughout the UI
/// (like PyCharm's compact mode) while keeping text sizes readable.
fn configure_style(ctx: &egui::Context, compact: bool) {
    use egui::FontFamily::{Monospace, Proportional};
    ctx.all_styles_mut(|style| {
        let button = if compact { 13.0 } else { 14.0 };
        style.text_styles = [
            (TextStyle::Heading, FontId::new(22.0, Proportional)),
            (TextStyle::Body, FontId::new(15.0, Proportional)),
            (TextStyle::Monospace, FontId::new(14.0, Monospace)),
            (TextStyle::Button, FontId::new(button, Proportional)),
            (TextStyle::Small, FontId::new(12.0, Proportional)),
        ]
        .into();
        if compact {
            style.spacing.button_padding = vec2(5.0, 1.0);
            style.spacing.item_spacing = vec2(6.0, 3.0);
            style.spacing.interact_size.y = 20.0;
            style.spacing.menu_margin = egui::Margin::same(4);
        } else {
            style.spacing.button_padding = vec2(7.0, 3.0);
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.interact_size.y = 24.0;
            style.spacing.menu_margin = egui::style::Spacing::default().menu_margin;
        }
        // Slightly stronger body text than egui's defaults, for comfortable reading.
        let text = if style.visuals.dark_mode { Color32::from_gray(218) } else { Color32::from_gray(32) };
        style.visuals.widgets.noninteractive.fg_stroke.color = text;
        // Round corners: windows, dialogs, menus and tooltips. (Buttons, tabs and fields keep
        // egui's 6 px; any rounder and checkboxes turn into circles.)
        style.visuals.window_corner_radius = egui::CornerRadius::same(12);
        style.visuals.menu_corner_radius = egui::CornerRadius::same(10);
    });
}

impl DotMdPadApp {
    /// Desktop: open `files`. `instance` is set when this is the running instance that other
    /// launches hand their files to.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        files: Vec<std::path::PathBuf>,
        instance: Option<crate::single_instance::Primary>,
    ) -> Self {
        let settings: Settings =
            cc.storage.and_then(|s| eframe::get_value(s, Settings::STORAGE_KEY)).unwrap_or_default();
        let mut app = Self::with_options(cc, files, settings, eframe::storage_dir("dotmdpad"));
        if let Some(instance) = instance {
            // Files that arrived while starting up, then everything later.
            for message in instance.waiting() {
                app.open_files(&cc.egui_ctx, message);
            }
            let (tx, ctx) = (app.tx.clone(), cc.egui_ctx.clone());
            instance.listen(move |files| {
                let _ = tx.send(Msg::OpenFiles(files));
                ctx.request_repaint();
            });
            app.instance = Some(instance);
        }
        // Windows: once, point out that installing makes .md files open with a double-click.
        #[cfg(windows)]
        if !app.settings.install_offered
            && app.toast.is_none()
            && app.can_install()
            && crate::install::Layout::standard().is_some_and(|l| !crate::install::is_installed(&l))
        {
            app.settings.install_offered = true;
            app.notify_with_action(
                &cc.egui_ctx,
                "Tip: install dotMDpad to open Markdown files with a double-click",
                "Install…",
                ToastAction::Install,
            );
        }
        app
    }

    #[cfg(target_arch = "wasm32")]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings: Settings =
            cc.storage.and_then(|s| eframe::get_value(s, Settings::STORAGE_KEY)).unwrap_or_default();
        Self::with_options(cc, Vec::new(), settings, None)
    }

    /// Start with the given settings and data folder (crash recovery, version history). Tests
    /// use their own folder.
    fn with_options(
        cc: &eframe::CreationContext<'_>,
        files: Vec<std::path::PathBuf>,
        mut settings: Settings,
        data_dir: Option<std::path::PathBuf>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        egui_extras::install_image_loaders(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        add_fallback_fonts(ctx);
        configure_style(ctx, settings.compact_ui);
        #[cfg(not(target_arch = "wasm32"))]
        ctx.send_viewport_cmd(ViewportCommand::Decorations(!settings.compact_ui));
        ctx.set_theme(settings.theme.preference());

        #[cfg(not(target_arch = "wasm32"))]
        let spelling_dir = data_dir.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let disk = disk::DiskState::start(data_dir);
        #[cfg(target_arch = "wasm32")]
        let _ = (data_dir, &files);

        let first_run = !settings.seen_welcome;
        settings.seen_welcome = true;
        let (tx, rx) = channel();
        let mut app = Self {
            doc: Document::default(),
            tabs: vec![tabs::Tab::new(1)],
            active: 0,
            next_uid: 1,
            quit_discarded: Vec::new(),
            close_queue: Vec::new(),
            close_then_show: None,
            closed_files: Vec::new(),
            settings,
            md_cache: CommonMarkCache::default(),
            help_cache: CommonMarkCache::default(),
            highlight_cache: highlight::Cache::default(),
            editor_id: tabs::editor_id(1),
            find_id: Id::unique("dotmdpad-find"),
            selection: 0..0,
            scroll_to_cursor: false,
            find: FindState::default(),
            sync: ScrollSync::default(),
            undocked: None,
            pair: None,
            tab_drag: None,
            showing_other: false,
            bar_drag: None,
            undock_position: None,
            pane_headers: Vec::new(),
            outline: (u64::MAX, Vec::new()),
            stats: (u64::MAX, Stats::default()),
            pending: None,
            allow_close: false,
            show_cheatsheet: false,
            show_about: false,
            rename: None,
            toast: None,
            last_autoformat: None,
            undo_cache: None,
            last_title: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            pdf_busy: Default::default(),
            #[cfg(windows)]
            print_busy: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            disk,
            #[cfg(not(target_arch = "wasm32"))]
            pending_image: None,
            #[cfg(windows)]
            preview: None,
            #[cfg(windows)]
            preview_gen: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            instance: None,
            #[cfg(not(target_arch = "wasm32"))]
            history_view: None,
            #[cfg(windows)]
            install_dialog: None,
            #[cfg(not(target_arch = "wasm32"))]
            clipboard: None,
            #[cfg(not(target_arch = "wasm32"))]
            folders: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            spelling: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            link_picker: None,
            #[cfg(not(target_arch = "wasm32"))]
            backlinks: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            pending_open_file: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending_editor_link: None,
            #[cfg(not(target_arch = "wasm32"))]
            deferred_open_files: Vec::new(),
            tx,
            rx,
        };

        // Web: the documents kept in browser storage (older versions kept a single one).
        #[cfg(target_arch = "wasm32")]
        {
            let mut drafts = std::mem::take(&mut app.settings.drafts);
            drafts.extend(app.settings.draft.take());
            for draft in drafts.into_iter().filter(|d| !d.text.is_empty()) {
                let mut doc = Document::new_untitled(draft.text);
                doc.name = draft.name;
                app.open_in_tab(ctx, doc);
            }
            app.activate(ctx, app.settings.active_draft);
        }

        // Desktop: the files that were open last time, then unsaved work from a session that
        // ended without saving, then the file asked for on the command line.
        #[cfg(not(target_arch = "wasm32"))]
        {
            app.init_spelling(spelling_dir.as_deref());
            if app.settings.folder.as_ref().is_some_and(|f| !f.is_dir()) {
                app.settings.folder = None;
            }
            let session: Vec<_> = app.settings.open_files.iter().filter(|p| p.is_file()).cloned().collect();
            let session_active = app.settings.active_file;
            for path in &session {
                app.open_path(ctx, path.clone());
            }
            if !session.is_empty() {
                app.activate(ctx, session_active);
            }
            app.restore(ctx);
            for path in files {
                app.open_path(ctx, path);
            }
            if app.toast.as_ref().is_some_and(|t| t.action.is_none() && !t.error) {
                app.toast = None; // no "Opened …" noise at startup
            }
        }

        if first_run && app.tab_docs().all(|d| d.path.is_none() && d.text.is_empty()) {
            app.load(ctx, welcome_document());
        }
        app
    }

    // -----------------------------------------------------------------------
    // Notifications
    // -----------------------------------------------------------------------

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let until = ctx.input(|i| i.time) + 4.0;
        self.toast = Some(Toast { text: text.into(), error: false, until, action: None });
    }

    fn notify_with_action(
        &mut self,
        ctx: &egui::Context,
        text: impl Into<String>,
        label: &'static str,
        action: ToastAction,
    ) {
        let until = ctx.input(|i| i.time) + 12.0;
        self.toast = Some(Toast { text: text.into(), error: false, until, action: Some((label, action)) });
    }

    fn notify_error(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let text = text.into();
        log::warn!("{text}");
        let until = ctx.input(|i| i.time) + 8.0;
        self.toast = Some(Toast { text, error: true, until, action: None });
    }

    fn run_toast_action(&mut self, ctx: &egui::Context, action: ToastAction) {
        match action {
            ToastAction::RevertAutoformat => self.revert_autoformat(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            ToastAction::SaveForImage => self.save_for_image(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            ToastAction::DiscardRecovered => self.discard_recovered(ctx),
            #[cfg(target_arch = "wasm32")]
            ToastAction::SaveForImage | ToastAction::DiscardRecovered => {}
            #[cfg(windows)]
            ToastAction::Install => self.install_dialog = Some(install_ui::InstallDialog::Ask),
        }
    }

    // -----------------------------------------------------------------------
    // Auto-format
    // -----------------------------------------------------------------------

    /// Auto-format the selection, or the whole document if nothing is selected.
    fn autoformat(&mut self, ctx: &egui::Context) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        let sel = self.current_selection(ctx);
        let whole = sel.is_empty();
        let range = if whole { 0..self.char_count() } else { sel.clone() };
        let start_byte = editing::char_to_byte(&self.doc.text, range.start);
        let end_byte = editing::char_to_byte(&self.doc.text, range.end);
        let raw = self.doc.text[start_byte..end_byte].to_owned();
        // A selection further down the document gets "##" sections, not a "# Title".
        let at_top = self.doc.text[..start_byte].trim().is_empty() && !self.doc.text.contains("\n# ");
        let (formatted, report) = autoformat::autoformat_part(&raw, at_top);
        if formatted == raw {
            self.notify(ctx, "Auto-format: the text already looks like Markdown, nothing to change");
            return;
        }
        self.doc.text.replace_range(start_byte..end_byte, &formatted);
        self.doc.mark_changed();
        let new_end = range.start + formatted.chars().count();
        let new_sel = if whole { sel.start.min(new_end)..sel.start.min(new_end) } else { range.start..new_end };
        self.select_in_editor(ctx, new_sel, true);
        self.last_autoformat = Some(AutoformatUndo { start: range.start, formatted, raw });
        self.notify_with_action(
            ctx,
            format!("Auto-formatted: {}", report.summary()),
            "Undo auto-format",
            ToastAction::RevertAutoformat,
        );
    }

    /// Put back the raw text from the last auto-format, if it hasn't been edited since.
    fn revert_autoformat(&mut self, ctx: &egui::Context) {
        let Some(undo) = self.last_autoformat.take() else {
            return;
        };
        let start = editing::char_to_byte(&self.doc.text, undo.start);
        let end = start + undo.formatted.len();
        if self.doc.text.get(start..end) != Some(undo.formatted.as_str()) {
            self.notify_error(ctx, "The text was edited since. Use Undo (Ctrl+Z) instead.");
            return;
        }
        self.doc.text.replace_range(start..end, &undo.raw);
        self.doc.mark_changed();
        let caret = undo.start + undo.raw.chars().count();
        self.select_in_editor(ctx, caret..caret, true);
        self.notify(ctx, "Restored the original text");
    }

    /// Pasting into the editor: content copied from web pages and Word arrives as Markdown
    /// (keeping headings, links, lists, tables…), plain text is auto-formatted. Nothing is
    /// changed inside code blocks, and `Ctrl+Shift+V` always pastes the plain text.
    fn smart_paste(&mut self, ctx: &egui::Context) {
        if !ctx.memory(|m| m.has_focus(self.editor_id)) {
            return;
        }
        let Some(raw) = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Paste(s) => Some(s.clone()),
                _ => None,
            })
        }) else {
            return;
        };
        if ctx.input(|i| i.modifiers.shift) {
            return;
        }
        let sel = self.current_selection(ctx);
        let before = &self.doc.text[..editing::char_to_byte(&self.doc.text, sel.start)];
        if autoformat::ends_inside_fence(before) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.settings.paste_rich
            && let Some(markdown) = clipboard_markdown(&raw)
        {
            self.replace_paste(ctx, sel.start, markdown, raw, "Pasted with its formatting, as Markdown".to_owned(), "Paste as plain text");
            return;
        }
        if !self.settings.autoformat_paste {
            return;
        }
        let Some((formatted, report)) = autoformat::format_paste(before, &raw) else {
            return;
        };
        let message = format!("Pasted text auto-formatted: {}", report.summary());
        self.replace_paste(ctx, sel.start, formatted, raw, message, "Keep original");
    }

    /// Paste `text` instead of the clipboard's plain text `raw`, offering to undo that.
    fn replace_paste(&mut self, ctx: &egui::Context, start: usize, text: String, raw: String, message: String, undo: &'static str) {
        ctx.input_mut(|i| {
            for event in &mut i.events {
                if let egui::Event::Paste(s) = event {
                    s.clone_from(&text);
                }
            }
        });
        self.last_autoformat = Some(AutoformatUndo { start, formatted: text, raw });
        self.notify_with_action(ctx, message, undo, ToastAction::RevertAutoformat);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn paste_plain_text(&mut self, ctx: &egui::Context) {
        if !self.settings.view_mode.shows_editor() || !ctx.memory(|m| m.has_focus(self.editor_id)) {
            return;
        }
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        let Some(raw) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) else {
            return;
        };
        let (raw, _) = crate::document::normalize_newlines(raw);
        let sel = self.current_selection(ctx);
        let start = editing::char_to_byte(&self.doc.text, sel.start);
        let end = editing::char_to_byte(&self.doc.text, sel.end);
        self.doc.text.replace_range(start..end, &raw);
        self.doc.mark_changed();
        let caret = sel.start + raw.chars().count();
        self.select_in_editor(ctx, caret..caret, true);
    }

    // -----------------------------------------------------------------------
    // Document lifecycle
    // -----------------------------------------------------------------------

    /// Replace the active tab's document (no questions asked).
    fn load(&mut self, ctx: &egui::Context, doc: Document) {
        if let Some(path) = &doc.path {
            self.settings.add_recent(path.clone());
        }
        self.doc = doc;
        // Fresh cursor and undo history for the new document.
        TextEditState::default().store(ctx, self.editor_id);
        self.selection = 0..0;
        self.scroll_to_cursor = false;
        self.find.key = None;
        self.find.current = None;
        self.outline.0 = u64::MAX;
        self.stats.0 = u64::MAX;
        self.last_autoformat = None;
        self.undo_cache = None;
        self.sync = ScrollSync { drive_editor: Some(0.0), drive_preview: Some(0.0), ..Default::default() };
        self.md_cache = CommonMarkCache::default();
        self.highlight_cache = highlight::Cache::default();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending_image = None;
            self.spelling.key = None;
            self.spelling.other = None;
            self.spelling.menu = None;
            self.link_picker = None;
            self.history_view = None;
            let path = self.doc.path.clone();
            self.disk.remember(path.as_deref());
        }
    }

    /// Run an action. Closing a tab with unsaved changes asks first; quitting asks about each
    /// tab with unsaved changes in turn.
    fn request(&mut self, ctx: &egui::Context, action: Action) {
        if matches!(action, Action::CloseTab) {
            self.close_tabs(ctx, vec![self.active_uid()], None);
        } else {
            self.perform(ctx, action);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::New => {
                self.open_in_tab(ctx, Document::default());
                ctx.memory_mut(|m| m.request_focus(self.editor_id));
            }
            Action::Open => self.open_dialog(ctx),
            Action::OpenPath(path) => {
                #[cfg(not(target_arch = "wasm32"))]
                self.open_path(ctx, path);
                #[cfg(target_arch = "wasm32")]
                let _ = path;
            }
            Action::OpenDropped(file) => self.open_dropped(ctx, file),
            Action::OpenWelcome => self.open_in_tab(ctx, welcome_document()),
            Action::CloseTab => {
                // Close the tab the question was asked about (head of the queue).
                if !self.close_queue.is_empty() {
                    let uid = self.close_queue.remove(0);
                    if let Some(index) = self.tabs.iter().position(|t| t.uid == uid) {
                        self.activate(ctx, index);
                        self.remove_active_tab(ctx);
                    }
                } else {
                    self.remove_active_tab(ctx);
                }
                self.continue_closing(ctx);
            }
            Action::Quit => {
                let next_unsaved = self
                    .tab_docs()
                    .zip(self.tabs.iter().map(|t| t.uid))
                    .position(|(doc, uid)| doc.is_dirty() && !self.quit_discarded.contains(&uid));
                if let Some(index) = next_unsaved {
                    self.activate(ctx, index);
                    self.pending = Some(Pending { uid: self.active_uid(), action: Action::Quit });
                } else {
                    self.allow_close = true;
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                }
            }
        }
    }

    /// Answer the "save changes?" question asked for `pending`'s action.
    fn answer_unsaved(&mut self, ctx: &egui::Context, choice: UnsavedChoice) {
        let Some(Pending { uid, action }) = self.pending.take() else { return };
        if matches!(choice, UnsavedChoice::Cancel) {
            self.quit_discarded.clear();
            self.close_queue.clear();
            self.close_then_show = None;
            return;
        }
        // Always act on the tab the prompt belonged to, even if focus changed meanwhile.
        let Some(index) = self.tabs.iter().position(|t| t.uid == uid) else {
            if matches!(action, Action::CloseTab) {
                self.close_queue.retain(|&u| u != uid);
                self.continue_closing(ctx);
            } else if matches!(action, Action::Quit) {
                self.perform(ctx, Action::Quit);
            }
            return;
        };
        self.activate(ctx, index);
        match choice {
            UnsavedChoice::Save => {
                if self.save(ctx) {
                    self.perform(ctx, action);
                } else {
                    // Saving was cancelled: stop quitting or closing the other tabs too.
                    self.quit_discarded.clear();
                    self.close_queue.clear();
                    self.close_then_show = None;
                }
            }
            UnsavedChoice::DontSave => {
                if matches!(action, Action::Quit) {
                    self.quit_discarded.push(uid);
                }
                self.perform(ctx, action);
            }
            UnsavedChoice::Cancel => unreachable!(),
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = self.doc.path.as_ref().and_then(|p| p.parent()).map(std::path::Path::to_path_buf);
            if let Some(path) = platform::pick_open(dir.as_deref()) {
                self.open_path(ctx, path);
            }
        }
        #[cfg(target_arch = "wasm32")]
        platform::pick_open(self.tx.clone(), ctx.clone());
    }

    /// Files handed over by another launch of dotMDpad (double-click in Explorer, "Open with"…):
    /// open them in tabs and bring the window to the front.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_files(&mut self, ctx: &egui::Context, files: Vec<std::path::PathBuf>) {
        for path in files {
            self.open_path(ctx, path);
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Open a file in a new tab, or switch to its tab if it is already open.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_path(&mut self, ctx: &egui::Context, path: std::path::PathBuf) {
        let original = path;
        let path = std::path::absolute(&original).unwrap_or_else(|_| original.clone());
        if path.is_dir() {
            self.set_folder(ctx, path);
            return;
        }
        if let Some(index) = self.tab_with_path(&path) {
            self.activate(ctx, index);
            return;
        }
        match disk::read_document_file(&path) {
            Ok((bytes, identity)) => {
                let name = file_name_of(&path);
                self.open_in_tab(ctx, Document::from_bytes(name.clone(), Some(path), &bytes));
                self.disk.set_identity(identity);
                self.notify(ctx, format!("Opened {name}"));
            }
            Err(e) => {
                if !path.exists() {
                    self.settings.recent_files.retain(|p| p != &path && p != &original);
                }
                self.notify_error(ctx, format!("Could not open {}: {e}", path.display()));
            }
        }
    }

    fn open_dropped(&mut self, ctx: &egui::Context, file: egui::DroppedFileHandle) {
        #[cfg(not(target_arch = "wasm32"))]
        self.open_path(ctx, file.path().to_path_buf());
        #[cfg(target_arch = "wasm32")]
        platform::read_dropped(file, self.tx.clone(), ctx.clone());
    }

    /// Save to the current file (or ask where, for new documents). Returns `true` on success.
    fn save(&mut self, ctx: &egui::Context) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = self.doc.path.clone() else {
                return self.save_as(ctx);
            };
            match self.disk.doc.save_checked(&path, &self.doc, self.disk.history.as_ref(), true) {
                Ok(true) => {
                    self.doc.mark_saved();
                    self.disk.forget(self.active_uid());
                    self.notify(ctx, format!("Saved {}", self.doc.name));
                    true
                }
                Ok(false) => false,
                Err(e) => {
                    self.notify_error(ctx, format!("Could not save {}: {e}", path.display()));
                    false
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let name = platform::file_name_for_download(&self.doc.name, "md");
            match platform::download(&name, &self.doc.contents_for_saving(), "text/markdown") {
                Ok(()) => {
                    self.doc.mark_saved();
                    self.notify(ctx, format!("Downloaded {name}"));
                    true
                }
                Err(e) => {
                    self.notify_error(ctx, e);
                    false
                }
            }
        }
    }

    fn save_as(&mut self, ctx: &egui::Context) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = self.doc.path.as_ref().and_then(|p| p.parent()).map(std::path::Path::to_path_buf);
            let Some(path) = platform::pick_save(&self.doc.name, dir.as_deref()) else {
                return false;
            };
            let path = std::path::absolute(&path).unwrap_or(path);
            match disk::write_file(self.disk.history.as_ref(), &path, &self.doc) {
                Ok(()) => {
                    self.doc.name = file_name_of(&path);
                    self.doc.path = Some(path.clone());
                    self.doc.mark_saved();
                    self.disk.forget(self.active_uid());
                    self.disk.remember(Some(&path));
                    if self.settings.folder.as_ref().is_some_and(|f| path.starts_with(f)) {
                        self.scan_folder(ctx);
                    }
                    self.settings.add_recent(path);
                    self.notify(ctx, format!("Saved {}", self.doc.name));
                    true
                }
                Err(e) => {
                    self.notify_error(ctx, e);
                    false
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.save(ctx)
    }

    fn page_html(&self, kind: PageKind) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        let base = platform::base_url_for(self.doc.path.as_deref());
        #[cfg(target_arch = "wasm32")]
        let base: Option<String> = None;
        let nonce = platform::nonce();
        export::standalone_html(
            &self.doc.text,
            &PageOptions {
                title: self.doc.stem(),
                // Exported HTML keeps relative links so it works next to the .md file.
                base_url: if kind == PageKind::Html { None } else { base.as_deref() },
                auto_print_nonce: (kind == PageKind::Print).then_some(nonce.as_str()),
                page_size: (kind == PageKind::Pdf).then_some(self.settings.paper.css()),
            },
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn doc_dir(&self) -> Option<std::path::PathBuf> {
        self.doc.path.as_ref().and_then(|p| p.parent()).map(std::path::Path::to_path_buf)
    }

    /// Print. On Windows this shows the Windows print dialog and prints directly; elsewhere
    /// (or if that isn't possible) it opens a print-ready page in the browser.
    fn print(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        if self.print_direct(ctx) {
            return;
        }
        self.print_in_browser(ctx);
    }

    /// Windows: print without a browser window. Returns false if the browser must be used.
    #[cfg(windows)]
    fn print_direct(&mut self, ctx: &egui::Context) -> bool {
        use std::sync::atomic::Ordering;
        if self.print_busy.load(Ordering::Relaxed) {
            self.notify(ctx, "Still sending the previous document to the printer…");
            return true;
        }
        // The page is laid out by an invisible Chromium-based browser, as for PDF export.
        let Some(browser) = crate::pdf::find_browser() else { return false };
        let job = match crate::winprint::print_dialog() {
            Ok(Some(job)) => job,
            Ok(None) => return true, // cancelled
            Err(e) => {
                log::warn!("{e}; printing via the browser instead");
                return false;
            }
        };
        let text = self.doc.text.clone();
        let title = self.doc.stem().to_owned();
        let base = platform::base_url_for(self.doc.path.as_deref());
        let (tx, busy, repaint) = (self.tx.clone(), self.print_busy.clone(), ctx.clone());
        busy.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            let result = (|| {
                let printer = job.open()?;
                // Lay the document out for exactly the chosen paper, so it prints 1:1.
                let (w, h) = printer.paper_mm();
                let size = format!("{w:.1}mm {h:.1}mm");
                let html = export::standalone_html(
                    &text,
                    &PageOptions { title: &title, base_url: base.as_deref(), auto_print_nonce: None, page_size: Some(&size) },
                );
                let pdf = std::env::temp_dir().join(format!("dotmdpad-print-{}.pdf", platform::nonce()));
                let printed = crate::pdf::html_to_pdf(&browser, &html, &pdf)
                    .and_then(|()| printer.print_pdf(&job, &pdf, &title, None));
                let _ = std::fs::remove_file(&pdf);
                printed.map(|pages| {
                    format!("Sent {pages} page{} to {}", if pages == 1 { "" } else { "s" }, printer.name())
                })
            })();
            busy.store(false, Ordering::Relaxed);
            let _ = tx.send(match result {
                Ok(msg) => Msg::Info(msg),
                Err(e) => Msg::Error(format!("{e} You can also use File › Print via browser.")),
            });
            repaint.request_repaint();
        });
        true
    }

    /// Open a print-ready page in the browser, which shows its own print dialog.
    fn print_in_browser(&mut self, ctx: &egui::Context) {
        let html = self.page_html(PageKind::Print);
        match platform::print(&html, self.doc.stem()) {
            Ok(msg) => self.notify(ctx, msg),
            Err(e) => self.notify_error(ctx, e),
        }
    }

    /// Export a PDF. On the desktop this renders with an installed Chromium-based browser in
    /// the background; on the web (or without such a browser) it falls back to the print dialog.
    fn export_pdf(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::atomic::Ordering;
            if self.pdf_busy.load(Ordering::Relaxed) {
                self.notify(ctx, "A PDF is already being created…");
                return;
            }
            let Some(browser) = crate::pdf::find_browser() else {
                self.print(ctx);
                self.notify_error(
                    ctx,
                    "No Chrome, Edge or Chromium found for PDF export. Choose “Save as PDF” in the print dialog instead.",
                );
                return;
            };
            let dir = self.doc_dir();
            let Some(path) = platform::pick_save_export(self.doc.stem(), "PDF document", "pdf", dir.as_deref()) else {
                return;
            };
            let html = self.page_html(PageKind::Pdf);
            let (tx, busy, repaint) = (self.tx.clone(), self.pdf_busy.clone(), ctx.clone());
            busy.store(true, Ordering::Relaxed);
            std::thread::spawn(move || {
                let msg = match crate::pdf::html_to_pdf(&browser, &html, &path) {
                    Ok(()) => Msg::Info(format!("Exported {}", file_name_of(&path))),
                    Err(e) => Msg::Error(e),
                };
                busy.store(false, Ordering::Relaxed);
                let _ = tx.send(msg);
                repaint.request_repaint();
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.print(ctx);
            self.notify(ctx, "In the print dialog, choose “Save as PDF” as the destination.");
        }
    }

    /// Export an OpenDocument Text file (.odt), embedding local images.
    fn export_odt(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = self.doc_dir();
            let Some(path) =
                platform::pick_save_export(self.doc.stem(), "OpenDocument Text", "odt", dir.as_deref())
            else {
                return;
            };
            let doc_path = self.doc.path.clone();
            let resolve = move |url: &str| platform::read_image(doc_path.as_deref(), url);
            let result = crate::odt::markdown_to_odt(&self.doc.text, self.doc.stem(), self.settings.paper, &resolve)
                .and_then(|bytes| platform::write(&path, bytes));
            match result {
                Ok(()) => self.notify(ctx, format!("Exported {}", file_name_of(&path))),
                Err(e) => self.notify_error(ctx, e),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            // The browser can't read local image files, so images become their alt text.
            let result = crate::odt::markdown_to_odt(&self.doc.text, self.doc.stem(), self.settings.paper, &|_| None);
            let name = platform::file_name_for_download(&self.doc.name, "odt");
            match result.and_then(|bytes| {
                platform::download_bytes(&name, &bytes, "application/vnd.oasis.opendocument.text")
            }) {
                Ok(()) => self.notify(ctx, format!("Downloaded {name}")),
                Err(e) => self.notify_error(ctx, e),
            }
        }
    }

    /// Items of the "Export" menu (used by the File menu and the toolbar).
    fn export_menu(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pdf_label = if IS_WEB { "PDF (via print dialog)…" } else { "PDF…" };
        if ui.button(pdf_label).clicked() {
            self.export_pdf(ctx);
        }
        if ui.button("OpenDocument Text (.odt)…").clicked() {
            self.export_odt(ctx);
        }
        if ui.button("HTML…").clicked() {
            self.export_html(ctx);
        }
        ui.separator();
        ui.menu_button("Paper size", |ui| {
            for paper in [PaperSize::A4, PaperSize::Letter] {
                if ui.selectable_label(self.settings.paper == paper, paper.label()).clicked() {
                    self.settings.paper = paper;
                }
            }
        });
    }

    fn export_html(&mut self, ctx: &egui::Context) {
        let html = self.page_html(PageKind::Html);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = self.doc_dir();
            if let Some(path) = platform::pick_save_export(self.doc.stem(), "HTML", "html", dir.as_deref()) {
                match platform::write(&path, &html) {
                    Ok(()) => self.notify(ctx, format!("Exported {}", file_name_of(&path))),
                    Err(e) => self.notify_error(ctx, e),
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let name = platform::file_name_for_download(&self.doc.name, "html");
            match platform::download(&name, &html, "text/html") {
                Ok(()) => self.notify(ctx, format!("Downloaded {name}")),
                Err(e) => self.notify_error(ctx, e),
            }
        }
    }

    fn copy_html(&mut self, ctx: &egui::Context) {
        ctx.copy_text(export::markdown_to_html(&self.doc.text));
        self.notify(ctx, "HTML copied to the clipboard");
    }

    /// Copy the selection (or the whole document) with its formatting, for pasting into
    /// Outlook, Teams, Word… Programs that only take plain text get the Markdown.
    #[cfg(not(target_arch = "wasm32"))]
    fn copy_formatted(&mut self, ctx: &egui::Context) {
        let sel = if self.settings.view_mode.shows_editor() { self.current_selection(ctx) } else { 0..0 };
        let (markdown, what) = if sel.is_empty() {
            (self.doc.text.clone(), "The document")
        } else {
            let start = editing::char_to_byte(&self.doc.text, sel.start);
            let end = editing::char_to_byte(&self.doc.text, sel.end);
            (self.doc.text[start..end].to_owned(), "The selection")
        };
        if markdown.trim().is_empty() {
            self.notify(ctx, "Nothing to copy");
            return;
        }
        let base = platform::base_url_for(self.doc.path.as_deref());
        let html = export::clipboard_html(&markdown, base.as_deref());
        // Keep the clipboard object: on Linux the copied data only lives as long as it does.
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        let result = match &mut self.clipboard {
            Some(clipboard) => clipboard.set().html(html, Some(markdown)).map_err(|e| e.to_string()),
            None => Err("the clipboard is not available".to_owned()),
        };
        match result {
            Ok(()) => self.notify(ctx, format!("{what} was copied with its formatting: paste it into an e-mail, chat or Word")),
            Err(e) => {
                self.clipboard = None;
                self.notify_error(ctx, format!("Could not copy: {e}"));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Editing
    // -----------------------------------------------------------------------

    fn char_count(&self) -> usize {
        self.doc.text.chars().count()
    }

    /// The current editor selection as sorted character indices.
    fn current_selection(&self, ctx: &egui::Context) -> Range<usize> {
        let len = self.char_count();
        let state_sel = TextEditState::load(ctx, self.editor_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| {
                let range = r.as_sorted_char_range();
                range.start.0.min(len)..range.end.0.min(len)
            })
            .unwrap_or(len..len);
        // Unfocused egui `TextEdit` collapses non-empty selections to their primary end;
        // recover the range preserved in `self.selection` by Find/Go-to.
        if !ctx.memory(|m| m.has_focus(self.editor_id))
            && !self.selection.is_empty()
            && state_sel == (self.selection.end.min(len)..self.selection.end.min(len))
        {
            self.selection.start.min(len)..self.selection.end.min(len)
        } else {
            state_sel
        }
    }

    /// Select `range` (character indices) in the editor, focus it and scroll it into view.
    fn select_in_editor(&mut self, ctx: &egui::Context, range: Range<usize>, focus: bool) {
        let mut state = TextEditState::load(ctx, self.editor_id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end))));
        state.store(ctx, self.editor_id);
        if focus {
            ctx.memory_mut(|m| m.request_focus(self.editor_id));
        }
        self.selection = range;
        self.scroll_to_cursor = true;
    }

    fn apply_format(&mut self, ctx: &egui::Context, format: Format) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        let sel = self.current_selection(ctx);
        let text = &mut self.doc.text;
        let new_sel = match format {
            Format::Bold => editing::toggle_wrap(text, sel, "**", "bold text"),
            Format::Italic => editing::toggle_wrap(text, sel, "*", "italic text"),
            Format::Strike => editing::toggle_wrap(text, sel, "~~", "strikethrough"),
            Format::Code => editing::toggle_wrap(text, sel, "`", "code"),
            Format::Link => editing::insert_link(text, sel),
            Format::Image => editing::insert_image(text, sel),
            Format::Heading(level) => editing::set_heading(text, sel, level),
            Format::Bullet => editing::toggle_line_kind(text, sel, LineKind::Bullet),
            Format::Numbered => editing::toggle_line_kind(text, sel, LineKind::Numbered),
            Format::Task => editing::toggle_line_kind(text, sel, LineKind::Task),
            Format::Quote => editing::toggle_line_kind(text, sel, LineKind::Quote),
            Format::CodeBlock => editing::insert_code_block(text, sel),
            Format::Table => editing::insert_table(text, sel),
            Format::Rule => editing::insert_rule(text, sel),
        };
        self.doc.mark_changed();
        self.select_in_editor(ctx, new_sel, true);
    }

    fn undo_redo(&mut self, ctx: &egui::Context, redo: bool) {
        let Some(mut state) = TextEditState::load(ctx, self.editor_id) else {
            return;
        };
        let mut undoer = state.undoer();
        let current = (state.cursor.char_range().unwrap_or_default(), self.doc.text.clone());
        let restored = if redo { undoer.redo(&current).cloned() } else { undoer.undo(&current).cloned() };
        if let Some((cursor, text)) = restored {
            self.doc.text = text;
            self.doc.mark_changed();
            state.cursor.set_char_range(Some(cursor));
            let r = cursor.as_sorted_char_range();
            self.selection = r.start.0..r.end.0;
            self.scroll_to_cursor = true;
        }
        self.undo_cache = None;
        state.set_undoer(undoer);
        state.store(ctx, self.editor_id);
        ctx.memory_mut(|m| m.request_focus(self.editor_id));
    }

    fn can_undo_redo(&mut self, ctx: &egui::Context) -> (bool, bool) {
        let bucket = (ctx.input(|i| i.time) * 4.0) as u64;
        let rev = self.doc.revision;
        let id = self.editor_id;
        if let Some((r, eid, b, cached)) = self.undo_cache
            && r == rev
            && eid == id
            && b == bucket
        {
            return cached;
        }
        let state = TextEditState::load(ctx, id).map_or((false, false), |state| {
            let undoer = state.undoer();
            let current = (state.cursor.char_range().unwrap_or_default(), self.doc.text.clone());
            (undoer.has_undo(&current), undoer.has_redo(&current))
        });
        self.undo_cache = Some((rev, id, bucket, state));
        state
    }

    fn change_font_size(&mut self, delta: f32) {
        self.settings.editor_font_size = (self.settings.editor_font_size + delta).clamp(MIN_FONT, MAX_FONT);
    }

    // -----------------------------------------------------------------------
    // Find & replace
    // -----------------------------------------------------------------------

    fn open_find(&mut self, ctx: &egui::Context, replace: bool) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        self.find.open = true;
        self.find.show_replace = replace;
        self.find.focus_query = true;
        // Seed the search with a short single-line selection.
        let sel = self.current_selection(ctx);
        if !sel.is_empty() && sel.len() < 100 {
            let selected: String = self.doc.text.chars().skip(sel.start).take(sel.len()).collect();
            if !selected.contains('\n') {
                self.find.query = selected;
            }
        }
    }

    fn refresh_matches(&mut self) {
        let key = (self.doc.revision, self.find.query.clone(), self.find.case_sensitive);
        if self.find.key.as_ref() != Some(&key) {
            self.find.matches = find::find_all(&self.doc.text, &self.find.query, self.find.case_sensitive);
            self.find.key = Some(key);
            if self.find.current.is_some_and(|i| i >= self.find.matches.len()) {
                self.find.current = None;
            }
        }
    }

    fn goto_match(&mut self, ctx: &egui::Context, forward: bool) {
        self.refresh_matches();
        let sel = self.current_selection(ctx);
        let idx = if forward {
            find::next_match(&self.find.matches, if sel.is_empty() { sel.start } else { sel.start + 1 })
        } else {
            find::prev_match(&self.find.matches, if sel.is_empty() { sel.end } else { sel.end.saturating_sub(1) })
        };
        self.find.current = idx;
        if let Some(i) = idx {
            let range = self.find.matches[i].clone();
            self.select_in_editor(ctx, range, false);
        }
    }

    fn replace_current(&mut self, ctx: &egui::Context) {
        self.refresh_matches();
        let sel = self.current_selection(ctx);
        if self.find.matches.contains(&sel) {
            find::replace_range(&mut self.doc.text, sel.clone(), &self.find.replacement);
            self.doc.mark_changed();
            let caret = sel.start + self.find.replacement.chars().count();
            self.select_in_editor(ctx, caret..caret, false);
        }
        self.goto_match(ctx, true);
    }

    fn replace_all(&mut self, ctx: &egui::Context) {
        let n = find::replace_all(&mut self.doc.text, &self.find.query, &self.find.replacement, self.find.case_sensitive);
        if n > 0 {
            self.doc.mark_changed();
        }
        self.notify(ctx, format!("Replaced {n} occurrence{}", if n == 1 { "" } else { "s" }));
    }

    // -----------------------------------------------------------------------
    // Frame handling
    // -----------------------------------------------------------------------

    /// True while any modal dialog is open and must isolate keyboard shortcuts / external events.
    fn has_modal_open(&self) -> bool {
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut open = self.pending.is_some() || self.rename.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        {
            open = open
                || (self.disk.doc.conflict.is_some() && !self.disk.doc.conflict_deferred)
                || self.folders.has_modal_open()
                || self.history_view.is_some()
                || self.pending_open_file.is_some();
        }
        #[cfg(windows)]
        {
            open = open || self.install_dialog.is_some() || self.preview.is_some();
        }
        open
    }

    /// Run shortcuts inside a child viewport and bring the main window forward if a modal opens.
    pub(super) fn handle_child_shortcuts(&mut self, ctx: &egui::Context) {
        let had_modal = self.has_modal_open();
        self.handle_shortcuts(ctx);
        if !had_modal && self.has_modal_open() {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
        }
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.has_modal_open() {
            return;
        }
        let pressed = |sc: &KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(sc));

        // More specific (with Shift) shortcuts first.
        if pressed(&SC_PREV_TAB) || pressed(&SC_PREV_TAB_ALT) {
            self.cycle_tabs(ctx, -1);
        }
        if pressed(&SC_NEXT_TAB) || pressed(&SC_NEXT_TAB_ALT) {
            self.cycle_tabs(ctx, 1);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if pressed(&SC_REOPEN_TAB) {
            self.reopen_closed_tab(ctx);
        }
        if pressed(&SC_NEW_TAB) {
            self.request(ctx, Action::New);
        }
        if pressed(&SC_CLOSE_TAB) {
            self.request(ctx, Action::CloseTab);
        }
        if pressed(&SC_SAVE_AS) {
            self.save_as(ctx);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if ctx.memory(|m| m.has_focus(self.editor_id)) && pressed(&SC_PASTE_PLAIN) {
                self.paste_plain_text(ctx);
            }
            if pressed(&SC_COPY_FORMATTED) {
                self.copy_formatted(ctx);
            }
            // Before Ctrl+N, Ctrl+F and Ctrl+H, which would also match these.
            if pressed(&SC_GO_TO_FILE) {
                self.go_to_file();
            }
            if pressed(&SC_FIND_IN_FOLDER) {
                self.find_in_folder(ctx);
            }
            if pressed(&SC_FOLDER) {
                self.toggle_folder(ctx);
            }
            if pressed(&SC_NEXT_MISTAKE) {
                self.next_spelling_mistake(ctx);
            }
        }
        if pressed(&SC_AUTOFORMAT) {
            self.autoformat(ctx);
        }
        if pressed(&SC_OUTLINE) {
            self.settings.show_outline = !self.settings.show_outline;
        }
        if pressed(&SC_FONT_UP) {
            self.change_font_size(1.0);
        }
        if pressed(&SC_FONT_DOWN) {
            self.change_font_size(-1.0);
        }
        #[cfg(windows)]
        if pressed(&SC_PRINT_PREVIEW) {
            self.open_print_preview(ctx);
        }
        if pressed(&SC_NEW) {
            self.request(ctx, Action::New);
        }
        if pressed(&SC_OPEN) {
            self.request(ctx, Action::Open);
        }
        if pressed(&SC_SAVE) {
            self.save(ctx);
        }
        if pressed(&SC_PRINT) {
            self.print(ctx);
        }
        // Replace before Find: on macOS Replace is Cmd+Option+F.
        if pressed(&SC_REPLACE) {
            self.open_find(ctx, true);
        }
        if pressed(&SC_FIND) {
            self.open_find(ctx, false);
        }
        for (sc, mode) in [(SC_EDITOR, ViewMode::Editor), (SC_SPLIT, ViewMode::Split), (SC_PREVIEW, ViewMode::Preview)] {
            if pressed(&sc) {
                self.dock(ctx);
                self.settings.view_mode = mode;
            }
        }
        if !IS_WEB && pressed(&SC_QUIT) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
        }
        if self.settings.view_mode.shows_editor() && ctx.memory(|m| m.has_focus(self.editor_id)) {
            for (sc, f) in [(SC_BOLD, Format::Bold), (SC_ITALIC, Format::Italic), (SC_LINK, Format::Link), (SC_CODE, Format::Code)] {
                if pressed(&sc) {
                    self.apply_format(ctx, f);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let link_picker_open = self.link_picker.is_some();
        #[cfg(target_arch = "wasm32")]
        let link_picker_open = false;
        if self.find.open && !link_picker_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.find.open = false;
            ctx.memory_mut(|m| m.request_focus(self.editor_id));
        }
        if !IS_WEB && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F11)) {
            let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = format!("{}{} — dotMDpad", if self.doc.is_dirty() { "\u{25CF} " } else { "" }, self.doc.name);
        if title != self.last_title {
            #[cfg(not(target_arch = "wasm32"))]
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            #[cfg(target_arch = "wasm32")]
            {
                let _ = ctx;
                platform::set_title(&title);
            }
            self.last_title = title;
        }
    }

    // -----------------------------------------------------------------------
    // UI: menus and toolbar
    // -----------------------------------------------------------------------

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
    }

    /// The File/Edit/Format/View/Help menus. Shown in the menu bar, or, in compact mode,
    /// as submenus of the ☰ button at the start of the toolbar (like PyCharm's compact UI).
    fn menus(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let sc = |s: &KeyboardShortcut| ctx.format_shortcut(s);
        {
            ui.menu_button("File", |ui| {
                if ui.add(egui::Button::new("New").shortcut_text(sc(&SC_NEW))).clicked() {
                    self.request(&ctx, Action::New);
                }
                if ui.add(egui::Button::new("Open…").shortcut_text(sc(&SC_OPEN))).clicked() {
                    self.request(&ctx, Action::Open);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if ui.button("Open Folder…").on_hover_text("Show a folder's Markdown files in the sidebar").clicked() {
                        self.open_folder_dialog(&ctx);
                    }
                    if self.settings.folder.is_some() && ui.button("Close Folder").clicked() {
                        self.close_folder();
                    }
                    if ui
                        .add(egui::Button::new("Go to File…").shortcut_text(sc(&SC_GO_TO_FILE)))
                        .on_hover_text("Open a file in the folder (or a recent file) by typing part of its name")
                        .clicked()
                    {
                        self.go_to_file();
                    }
                }
                if !IS_WEB {
                    ui.add_enabled_ui(!self.settings.recent_files.is_empty(), |ui| {
                        ui.menu_button("Open Recent", |ui| {
                            let mut chosen = None;
                            for path in &self.settings.recent_files {
                                let label = file_name_of(path);
                                if ui.button(label).on_hover_text(path.display().to_string()).clicked() {
                                    chosen = Some(path.clone());
                                }
                            }
                            ui.separator();
                            if ui.button("Clear Recent").clicked() {
                                self.settings.recent_files.clear();
                            }
                            if let Some(path) = chosen {
                                self.request(&ctx, Action::OpenPath(path));
                            }
                        });
                    });
                }
                ui.separator();
                let save_label = if IS_WEB { "Download .md" } else { "Save" };
                if ui.add(egui::Button::new(save_label).shortcut_text(sc(&SC_SAVE))).clicked() {
                    self.save(&ctx);
                }
                if IS_WEB {
                    if ui.button("Rename…").clicked() {
                        self.rename = Some(self.doc.name.clone());
                    }
                } else if ui.add(egui::Button::new("Save As…").shortcut_text(sc(&SC_SAVE_AS))).clicked() {
                    self.save_as(&ctx);
                }
                if !IS_WEB {
                    ui.checkbox(&mut self.settings.auto_save, "Auto-save").on_hover_text(AUTO_SAVE_HINT);
                }
                ui.separator();
                if ui.add(egui::Button::new("Close Tab").shortcut_text(sc(&SC_CLOSE_TAB))).clicked() {
                    self.request(&ctx, Action::CloseTab);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .add_enabled(
                        self.can_reopen_tab(),
                        egui::Button::new("Reopen Closed Tab").shortcut_text(sc(&SC_REOPEN_TAB)),
                    )
                    .clicked()
                {
                    self.reopen_closed_tab(&ctx);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .add_enabled(self.doc.path.is_some(), egui::Button::new("Version History…"))
                    .on_hover_text("Earlier versions of this file: compare and restore")
                    .clicked()
                {
                    self.open_history(&ctx);
                }
                ui.separator();
                if ui.add(egui::Button::new("Print…").shortcut_text(sc(&SC_PRINT))).clicked() {
                    self.print(&ctx);
                }
                #[cfg(windows)]
                if ui.add(egui::Button::new("Print Preview…").shortcut_text(sc(&SC_PRINT_PREVIEW))).clicked() {
                    self.open_print_preview(&ctx);
                }
                #[cfg(windows)]
                if ui
                    .button("Print via browser…")
                    .on_hover_text("Open a print preview in your web browser and print from there")
                    .clicked()
                {
                    self.print_in_browser(&ctx);
                }
                ui.menu_button("Export", |ui| self.export_menu(ui, &ctx));
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .add(egui::Button::new("Copy Formatted").shortcut_text(sc(&SC_COPY_FORMATTED)))
                    .on_hover_text(COPY_FORMATTED_HINT)
                    .clicked()
                {
                    self.copy_formatted(&ctx);
                }
                if ui.button("Copy as HTML").on_hover_text("Copy the document as HTML source code").clicked() {
                    self.copy_html(&ctx);
                }
                if !IS_WEB {
                    ui.separator();
                    if ui.add(egui::Button::new("Quit").shortcut_text(sc(&SC_QUIT))).clicked() {
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                    }
                }
            });

            ui.menu_button("Edit", |ui| {
                let (can_undo, can_redo) = self.can_undo_redo(&ctx);
                if ui.add_enabled(can_undo, egui::Button::new("Undo").shortcut_text(sc(&cmd(Key::Z)))).clicked() {
                    self.undo_redo(&ctx, false);
                }
                if ui.add_enabled(can_redo, egui::Button::new("Redo").shortcut_text(sc(&cmd(Key::Y)))).clicked() {
                    self.undo_redo(&ctx, true);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .add(egui::Button::new("Copy Formatted").shortcut_text(sc(&SC_COPY_FORMATTED)))
                    .on_hover_text(COPY_FORMATTED_HINT)
                    .clicked()
                {
                    self.copy_formatted(&ctx);
                }
                ui.separator();
                if ui.add(egui::Button::new("Find…").shortcut_text(sc(&SC_FIND))).clicked() {
                    self.open_find(&ctx, false);
                }
                if ui.add(egui::Button::new("Replace…").shortcut_text(sc(&SC_REPLACE))).clicked() {
                    self.open_find(&ctx, true);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if ui
                        .add(egui::Button::new("Find in Folder…").shortcut_text(sc(&SC_FIND_IN_FOLDER)))
                        .on_hover_text("Search every file in the open folder")
                        .clicked()
                    {
                        self.find_in_folder(&ctx);
                    }
                    ui.separator();
                    ui.menu_button("Spelling", |ui| self.spelling_submenu(ui, &sc(&SC_NEXT_MISTAKE)));
                }
                ui.separator();
                if ui.button("Select All").clicked() {
                    let len = self.char_count();
                    self.select_in_editor(&ctx, 0..len, true);
                }
                ui.checkbox(&mut self.settings.smart_lists, "Continue lists on Enter");
                if !IS_WEB {
                    ui.checkbox(&mut self.settings.paste_rich, "Paste formatting from web pages and Word")
                        .on_hover_text("Keep headings, bold, links, lists and tables as Markdown. Ctrl+Shift+V pastes plain text.");
                }
                ui.checkbox(&mut self.settings.autoformat_paste, "Auto-format pasted text")
                    .on_hover_text("Turn pasted plain text (notes, e-mails, spreadsheet cells) into Markdown");
            });

            ui.menu_button("Format", |ui| {
                if ui
                    .add(egui::Button::new("✨ Auto-format text").shortcut_text(sc(&SC_AUTOFORMAT)))
                    .on_hover_text("Turn raw text into tidy Markdown (the selection, or the whole document)")
                    .clicked()
                {
                    self.autoformat(&ctx);
                }
                ui.separator();
                let items: [(&str, Format, Option<KeyboardShortcut>); 14] = [
                    ("Bold", Format::Bold, Some(SC_BOLD)),
                    ("Italic", Format::Italic, Some(SC_ITALIC)),
                    ("Strikethrough", Format::Strike, None),
                    ("Inline code", Format::Code, Some(SC_CODE)),
                    ("Link", Format::Link, Some(SC_LINK)),
                    ("Image", Format::Image, None),
                    ("Heading 1", Format::Heading(1), None),
                    ("Heading 2", Format::Heading(2), None),
                    ("Heading 3", Format::Heading(3), None),
                    ("Bulleted list", Format::Bullet, None),
                    ("Numbered list", Format::Numbered, None),
                    ("Task list", Format::Task, None),
                    ("Quote", Format::Quote, None),
                    ("Code block", Format::CodeBlock, None),
                ];
                for (i, (label, f, shortcut)) in items.into_iter().enumerate() {
                    if i == 6 || i == 9 {
                        ui.separator();
                    }
                    let mut button = egui::Button::new(label);
                    if let Some(s) = shortcut {
                        button = button.shortcut_text(sc(&s));
                    }
                    if ui.add(button).clicked() {
                        self.apply_format(&ctx, f);
                    }
                }
                ui.separator();
                if ui.button("Table").clicked() {
                    self.apply_format(&ctx, Format::Table);
                }
                if ui.button("Horizontal rule").clicked() {
                    self.apply_format(&ctx, Format::Rule);
                }
            });

            ui.menu_button("View", |ui| {
                for (mode, s) in [(ViewMode::Editor, SC_EDITOR), (ViewMode::Split, SC_SPLIT), (ViewMode::Preview, SC_PREVIEW)] {
                    let label = match mode {
                        ViewMode::Editor => "Editor only",
                        ViewMode::Split => "Editor and preview",
                        ViewMode::Preview => "Preview only",
                    };
                    if ui
                        .add(egui::Button::selectable(self.undocked.is_none() && self.settings.view_mode == mode, label).shortcut_text(sc(&s)))
                        .clicked()
                    {
                        self.dock(&ctx);
                        self.settings.view_mode = mode;
                    }
                }
                match self.undocked {
                    None if self.pair.is_some() => {
                        let window = self.pair.as_ref().is_some_and(|p| p.window);
                        let label = if window { "Close the Second Window" } else { "Show One Document" };
                        if ui.button(label).on_hover_text("Back to one document at a time").clicked() {
                            self.close_pair(&ctx);
                        }
                    }
                    None => {
                        for pane in [undock::Pane::Preview, undock::Pane::Editor] {
                            let tip = format!(
                                "Show the {} in a window of its own (for example on a second screen)",
                                pane.label().to_lowercase()
                            );
                            if ui.button(format!("Undock {}", pane.label())).on_hover_text(tip).clicked() {
                                self.undock(pane);
                            }
                        }
                    }
                    Some(pane) => {
                        if ui.button(format!("Dock {}", pane.label())).on_hover_text("Put it back in the main window").clicked() {
                            self.dock(&ctx);
                        }
                    }
                }
                ui.separator();
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut visible = self.folder_visible();
                    if ui
                        .add(egui::Checkbox::new(&mut visible, "Folder sidebar"))
                        .on_hover_text(format!("The files in the open folder ({})", sc(&SC_FOLDER)))
                        .changed()
                    {
                        self.toggle_folder(&ctx);
                    }
                }
                ui.checkbox(&mut self.settings.show_outline, "Outline sidebar");
                ui.checkbox(&mut self.settings.sync_scroll, "Synchronized scrolling");
                ui.checkbox(&mut self.settings.limit_line_width, "Limit Line Width").on_hover_text(
                    "Keep text in a narrow, centered column on wide screens (Edit and Preview views). \
                     Off: lines use the full window width.",
                );
                let mut compact = self.settings.compact_ui;
                let compact_hint = if IS_WEB {
                    "Smaller toolbars and spacing; the menus move into the ☰ button"
                } else {
                    "Hide the native title bar and move the menus into the ☰ button. Turn off for classic mode."
                };
                if ui
                    .checkbox(&mut compact, "Compact mode")
                    .on_hover_text(compact_hint)
                    .changed()
                {
                    self.set_compact(&ctx, compact);
                    ui.close();
                }
                ui.separator();
                ui.menu_button("Theme", |ui| {
                    for theme in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
                        if ui.selectable_label(self.settings.theme == theme, theme.label()).clicked() {
                            self.settings.theme = theme;
                            ctx.set_theme(theme.preference());
                        }
                    }
                });
                ui.menu_button("Editor font size", |ui| {
                    if ui.add(egui::Button::new("Larger").shortcut_text(sc(&SC_FONT_UP))).clicked() {
                        self.change_font_size(1.0);
                    }
                    if ui.add(egui::Button::new("Smaller").shortcut_text(sc(&SC_FONT_DOWN))).clicked() {
                        self.change_font_size(-1.0);
                    }
                    if ui.button("Reset").clicked() {
                        self.settings.editor_font_size = Settings::default().editor_font_size;
                    }
                });
                ui.menu_button("Zoom", |ui| {
                    if ui.button("Zoom in").clicked() {
                        egui::gui_zoom::zoom_in(&ctx);
                    }
                    if ui.button("Zoom out").clicked() {
                        egui::gui_zoom::zoom_out(&ctx);
                    }
                    if ui.button("Reset zoom").clicked() {
                        ctx.set_zoom_factor(1.0);
                    }
                });
                if !IS_WEB {
                    ui.separator();
                    if ui.add(egui::Button::new("Toggle full screen").shortcut_text("F11")).clicked() {
                        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
                    }
                }
            });

            ui.menu_button("Help", |ui| {
                if ui.button("Markdown cheat sheet").clicked() {
                    self.show_cheatsheet = true;
                }
                if ui.button("Show welcome document").clicked() {
                    self.request(&ctx, Action::OpenWelcome);
                }
                ui.separator();
                #[cfg(windows)]
                if self.can_install() && ui.button("Install on This PC…").clicked() {
                    self.install_dialog = Some(install_ui::InstallDialog::Ask);
                }
                if ui.button("About dotMDpad").clicked() {
                    self.show_about = true;
                }
            });
        }
    }

    fn set_compact(&mut self, ctx: &egui::Context, compact: bool) {
        self.settings.compact_ui = compact;
        configure_style(ctx, compact);
        #[cfg(not(target_arch = "wasm32"))]
        ctx.send_viewport_cmd(ViewportCommand::Decorations(!compact));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn window_controls(ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let button = |ui: &mut Ui, icon, label| {
            let response = tool_button(ui, icon, label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
            response.clicked()
        };
        if button(ui, "×", "Close window") {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        let (icon, tip) = if maximized { ("🗗", "Restore window") } else { ("⊞", "Maximize window") };
        if button(ui, icon, tip) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if button(ui, "−", "Minimize window") {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let grip = ui
            .add(egui::Label::new("…").sense(egui::Sense::click_and_drag()))
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text("Drag to move the window; double-click to maximize or restore");
        if grip.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if grip.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let sc = |s: &KeyboardShortcut| ctx.format_shortcut(s);
        let editing = self.settings.view_mode.shows_editor();

        let compact = self.settings.compact_ui;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 2.0 } else { 4.0 };

            if compact {
                ui.menu_button("☰", |ui| self.menus(ui)).response.on_hover_text("Main menu");
                ui.separator();
            }
            if tool_button(ui, "🗋", format!("New document ({})", sc(&SC_NEW))).clicked() {
                self.request(&ctx, Action::New);
            }
            if tool_button(ui, "🗁", format!("Open… ({})", sc(&SC_OPEN))).clicked() {
                self.request(&ctx, Action::Open);
            }
            let save_tip = if IS_WEB { "Download as .md" } else { "Save" };
            if tool_button(ui, "💾", format!("{save_tip} ({})", sc(&SC_SAVE))).clicked() {
                self.save(&ctx);
            }
            if tool_button(ui, "🖶", format!("Print… ({})", sc(&SC_PRINT))).clicked() {
                self.print(&ctx);
            }
            ui.menu_button("⬇", |ui| self.export_menu(ui, &ctx))
                .response
                .on_hover_text("Export as PDF, OpenDocument (.odt) or HTML");
            ui.separator();

            ui.add_enabled_ui(editing, |ui| {
                let fmt_buttons: [(RichText, String, Format); 4] = [
                    (RichText::new("B").strong(), format!("Bold ({})", sc(&SC_BOLD)), Format::Bold),
                    (RichText::new("I").italics(), format!("Italic ({})", sc(&SC_ITALIC)), Format::Italic),
                    (RichText::new("S").strikethrough(), "Strikethrough".to_owned(), Format::Strike),
                    (RichText::new("</>").monospace(), format!("Inline code ({})", sc(&SC_CODE)), Format::Code),
                ];
                for (label, tip, f) in fmt_buttons {
                    if tool_button(ui, label, tip).clicked() {
                        self.apply_format(&ctx, f);
                    }
                }
                ui.separator();
                for level in 1..=3 {
                    if tool_button(ui, format!("H{level}"), format!("Heading {level}")).clicked() {
                        self.apply_format(&ctx, Format::Heading(level));
                    }
                }
                ui.separator();
                let block_buttons: [(&str, &str, Format); 9] = [
                    ("•", "Bulleted list", Format::Bullet),
                    ("1.", "Numbered list", Format::Numbered),
                    ("☑", "Task list", Format::Task),
                    ("“”", "Quote", Format::Quote),
                    ("🔗", "Link (Ctrl+K)", Format::Link),
                    ("🖼", "Image", Format::Image),
                    ("{ }", "Code block", Format::CodeBlock),
                    ("⊞", "Table", Format::Table),
                    ("―", "Horizontal rule", Format::Rule),
                ];
                for (label, tip, f) in block_buttons {
                    let tip = if f == Format::Link { format!("Link ({})", sc(&SC_LINK)) } else { tip.to_owned() };
                    if tool_button(ui, label, tip).clicked() {
                        self.apply_format(&ctx, f);
                    }
                }
                ui.separator();
                let tip = format!(
                    "Auto-format: turn raw text into Markdown ({})\nWorks on the selection, or the whole document",
                    sc(&SC_AUTOFORMAT)
                );
                if tool_button(ui, "✨", tip).clicked() {
                    self.autoformat(&ctx);
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let dark = ui.visuals().dark_mode;
                let (icon, tip, next) = if dark {
                    ("☀", "Switch to light theme", ThemeChoice::Light)
                } else {
                    ("🌙", "Switch to dark theme", ThemeChoice::Dark)
                };
                if tool_button(ui, icon, tip).clicked() {
                    self.settings.theme = next;
                    ctx.set_theme(next.preference());
                }
                let outline_btn = ui
                    .add(egui::Button::selectable(self.settings.show_outline, "☰ Outline"))
                    .on_hover_text(format!("Show headings ({})", sc(&SC_OUTLINE)));
                if outline_btn.clicked() {
                    self.settings.show_outline = !self.settings.show_outline;
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let tip = if self.settings.folder.is_some() {
                        format!("Show the files in the folder ({})", sc(&SC_FOLDER))
                    } else {
                        format!("Open a folder to see its files ({})", sc(&SC_FOLDER))
                    };
                    if ui.add(egui::Button::selectable(self.folder_visible(), "🗁 Files")).on_hover_text(tip).clicked() {
                        self.toggle_folder(&ctx);
                    }
                }
                ui.separator();
                // Segmented view switch (right-to-left, so reversed).
                for (mode, s) in [(ViewMode::Preview, SC_PREVIEW), (ViewMode::Split, SC_SPLIT), (ViewMode::Editor, SC_EDITOR)] {
                    let selected = self.undocked.is_none() && self.settings.view_mode == mode;
                    if ui
                        .add(egui::Button::selectable(selected, mode.label()))
                        .on_hover_text(format!("{} view ({})", mode.label(), sc(&s)))
                        .clicked()
                    {
                        self.dock(&ctx);
                        self.settings.view_mode = mode;
                    }
                }
                // Undocking applies to one document; with two, they are already apart.
                if self.pair.is_none() {
                    let (selected, tip) = match self.undocked {
                        Some(pane) => (true, format!("Put the {} back in this window", pane.label().to_lowercase())),
                        None => (false, "Open the preview in a window of its own (for example on a second screen)".to_owned()),
                    };
                    if ui.add(egui::Button::selectable(selected, "🗗")).on_hover_text(tip).clicked() {
                        if self.undocked.is_some() {
                            self.dock(&ctx);
                        } else {
                            self.undock(undock::Pane::Preview);
                        }
                    }
                }
            });
        });
    }

    // -----------------------------------------------------------------------
    // UI: panels
    // -----------------------------------------------------------------------

    fn status_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.stats.0 != self.doc.revision {
            self.stats = (self.doc.revision, Stats::of(&self.doc.text));
        }
        let stats = self.stats.1;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let weak = ui.visuals().weak_text_color();

            let name = RichText::new(&self.doc.name).strong();
            let resp = ui.label(name);
            if let Some(path) = &self.doc.path {
                resp.on_hover_text(path.display().to_string());
            }
            if self.doc.is_dirty() {
                ui.label(RichText::new("⏺ Unsaved changes").color(Color32::from_rgb(0xD9, 0x8C, 0x1F)));
            } else if self.doc.path.is_some() {
                ui.label(RichText::new("✔ Saved").color(weak));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.disk.doc.conflict.is_some() && self.disk.doc.conflict_deferred
                && ui.button("Resolve file conflict").on_hover_text("Auto-save is paused for this file.").clicked()
            {
                self.disk.doc.conflict_deferred = false;
            }
            if !IS_WEB {
                // One click to see and change whether changes are saved automatically.
                let (label, color) = if self.settings.auto_save {
                    ("Auto-save: on", ui.visuals().hyperlink_color)
                } else {
                    ("Auto-save: off", weak)
                };
                let toggle = egui::Button::new(RichText::new(label).color(color)).frame(false);
                if ui.add(toggle).on_hover_text(format!("{AUTO_SAVE_HINT}\n\nClick to turn it {}.", if self.settings.auto_save { "off" } else { "on" })).clicked() {
                    self.settings.auto_save = !self.settings.auto_save;
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            if self.pdf_busy.load(std::sync::atomic::Ordering::Relaxed) {
                ui.spinner();
                ui.label(RichText::new("Creating PDF…").color(weak));
            }
            #[cfg(windows)]
            if self.print_busy.load(std::sync::atomic::Ordering::Relaxed) {
                ui.spinner();
                ui.label(RichText::new("Printing…").color(weak));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                #[cfg(not(any(target_arch = "wasm32", target_os = "macos")))]
                if self.settings.compact_ui
                    && !ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
                {
                    let (rect, grip) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::drag());
                    let grip = grip
                        .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
                        .on_hover_text("Drag to resize the window");
                    let corner = rect.right_bottom() - vec2(2.0, 2.0);
                    for length in [4.0, 8.0, 12.0] {
                        ui.painter().line_segment(
                            [corner - vec2(length, 0.0), corner - vec2(0.0, length)],
                            egui::Stroke::new(1.0, weak),
                        );
                    }
                    if grip.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast));
                    }
                }
                let mut words = format!(
                    "{} word{} · {} characters",
                    stats.words,
                    if stats.words == 1 { "" } else { "s" },
                    stats.chars
                );
                if stats.words > 0 {
                    words.push_str(&format!(" · {} min read", stats.reading_minutes()));
                }
                ui.label(RichText::new(words).color(weak));
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(mistakes) = self.spelling_mistakes()
                    && mistakes > 0
                {
                    let text = format!("{mistakes} spelling mistake{}", if mistakes == 1 { "" } else { "s" });
                    let color = Color32::from_rgb(0xD0, 0x50, 0x50);
                    if ui
                        .add(egui::Button::new(RichText::new(text).color(color)).frame(false))
                        .on_hover_text(format!("Go to the next one ({})", ctx.format_shortcut(&SC_NEXT_MISTAKE)))
                        .clicked()
                    {
                        self.next_spelling_mistake(&ctx);
                    }
                }
                if self.settings.view_mode.shows_editor() {
                    let caret = self.selection.end.min(self.char_count());
                    let (line, col) = editing::line_col(&self.doc.text, caret);
                    let mut pos = format!("Ln {line}, Col {col}");
                    if !self.selection.is_empty() {
                        pos.push_str(&format!(" ({} selected)", self.selection.len()));
                    }
                    ui.label(RichText::new(pos).color(weak));
                }

                let now = ctx.input(|i| i.time);
                let mut clicked = None;
                if let Some(toast) = &self.toast {
                    if now < toast.until {
                        // Right-to-left layout: the button ends up after the message.
                        if let Some((label, action)) = toast.action
                            && ui.small_button(label).clicked()
                        {
                            clicked = Some(action);
                        }
                        let color = if toast.error { ui.visuals().error_fg_color } else { ui.visuals().hyperlink_color };
                        ui.label(RichText::new(&toast.text).color(color));
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(toast.until - now));
                    } else {
                        self.toast = None;
                    }
                }
                if let Some(action) = clicked {
                    self.toast = None;
                    self.run_toast_action(&ctx, action);
                }
            });
        });
    }

    fn outline_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.outline.0 != self.doc.revision {
            self.outline = (self.doc.revision, outline::headings(&self.doc.text));
        }
        ui.add_space(6.0);
        ui.label(RichText::new("OUTLINE").small().strong().color(ui.visuals().weak_text_color()));
        ui.add_space(2.0);
        if self.outline.1.is_empty() {
            ui.label(RichText::new("Headings (# Title) appear here.").color(ui.visuals().weak_text_color()));
            return;
        }
        let caret = self.selection.start;
        let active = self.outline.1.iter().rposition(|h| h.char_offset <= caret);
        let mut jump = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, heading) in self.outline.1.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(f32::from(heading.level.saturating_sub(1)) * 12.0);
                    let text = if heading.level == 1 { RichText::new(&heading.title).strong() } else { RichText::new(&heading.title) };
                    let label = egui::Button::selectable(active == Some(i), text).truncate();
                    if ui.add(label).on_hover_text(&heading.title).clicked() {
                        jump = Some(heading.clone());
                    }
                });
            }
        });
        if let Some(heading) = jump {
            if self.settings.view_mode.shows_editor() {
                self.select_in_editor(&ctx, heading.char_offset..heading.char_offset, true);
            } else {
                // The heading at the top of the preview.
                let lines = self.doc.text.lines().count().max(1) as f32;
                let y = crate::preview_map::y_for_line(&self.sync.placed, heading.line as f32)
                    .unwrap_or(heading.line as f32 / lines * self.sync.preview.max);
                self.sync.drive_preview = Some(y.clamp(0.0, self.sync.preview.max));
            }
        }
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_matches();
        let margin = if self.settings.compact_ui { egui::Margin::symmetric(6, 2) } else { egui::Margin::symmetric(10, 6) };
        let gap = self.pane_gap();
        egui::Frame::new()
            .inner_margin(margin)
            .outer_margin(egui::Margin { left: gap, right: gap, top: gap, bottom: 0 })
            .fill(ui.visuals().faint_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(PANE_RADIUS)
            .show(ui, |ui| {
            ui.horizontal(|ui| {
                let query = ui.add(
                    TextEdit::singleline(&mut self.find.query)
                        .id(self.find_id)
                        .hint_text("Find")
                        .desired_width(220.0),
                );
                if self.find.focus_query {
                    query.request_focus();
                    self.find.focus_query = false;
                }
                if query.changed() {
                    self.refresh_matches();
                    if let Some(i) = find::next_match(&self.find.matches, self.current_selection(&ctx).start) {
                        self.find.current = Some(i);
                        let range = self.find.matches[i].clone();
                        self.select_in_editor(&ctx, range, false);
                    } else {
                        self.find.current = None;
                    }
                }
                if query.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let backwards = ui.input(|i| i.modifiers.shift);
                    self.goto_match(&ctx, !backwards);
                    query.request_focus();
                }
                if ui.button("⏶").on_hover_text("Previous match (Shift+Enter)").clicked() {
                    self.goto_match(&ctx, false);
                }
                if ui.button("⏷").on_hover_text("Next match (Enter)").clicked() {
                    self.goto_match(&ctx, true);
                }
                if ui.selectable_label(self.find.case_sensitive, "Aa").on_hover_text("Match case").clicked() {
                    self.find.case_sensitive = !self.find.case_sensitive;
                    self.refresh_matches();
                }
                let count = self.find.matches.len();
                let status = match (count, self.find.current) {
                    _ if self.find.query.is_empty() => String::new(),
                    (0, _) => "No results".to_owned(),
                    (n, Some(i)) => format!("{} of {n}", i + 1),
                    (n, None) => format!("{n} found"),
                };
                ui.label(RichText::new(status).color(ui.visuals().weak_text_color()));

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("🗙").on_hover_text("Close (Esc)").clicked() {
                        self.find.open = false;
                    }
                    if !self.find.show_replace && ui.button("Replace…").clicked() {
                        self.find.show_replace = true;
                    }
                });
            });
            if self.find.show_replace {
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.find.replacement).hint_text("Replace with").desired_width(220.0));
                    let has = !self.find.matches.is_empty();
                    if ui.add_enabled(has, egui::Button::new("Replace")).clicked() {
                        self.replace_current(&ctx);
                    }
                    if ui.add_enabled(has, egui::Button::new("Replace all")).clicked() {
                        self.replace_all(&ctx);
                    }
                });
            }
        });
    }

    /// The Markdown source editor.
    fn editor(&mut self, ui: &mut Ui, max_width: Option<f32>) -> ScrollMetrics {
        let ctx = ui.ctx().clone();

        self.smart_paste(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.link_picker_keys(&ctx);

        // Smart Enter: continue (or end) lists and quotes.
        if self.settings.smart_lists
            && ctx.memory(|m| m.has_focus(self.editor_id))
            && ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none())
        {
            let sel = self.current_selection(&ctx);
            if sel.is_empty() {
                let mut text = self.doc.text.clone();
                if let Some(caret) = editing::continue_list(&mut text, sel.start) {
                    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                    self.doc.text = text;
                    self.doc.mark_changed();
                    self.select_in_editor(&ctx, caret..caret, true);
                }
            }
        }

        // Find matches are character ranges; the highlighter wants bytes.
        let (match_bytes, current_bytes) = if self.find.open && !self.find.query.is_empty() && !self.showing_other {
            self.refresh_matches();
            let text = &self.doc.text;
            let mut map = CharToByte::new(text);
            let bytes: Vec<Range<usize>> = self.find.matches.iter().map(|r| map.get(r.start)..map.get(r.end)).collect();
            let current = self.find.current.and_then(|i| bytes.get(i).cloned());
            (bytes, current)
        } else {
            (Vec::new(), None)
        };

        let font_size = self.settings.editor_font_size;
        let dark = ui.visuals().dark_mode;
        // Per-tab ids: each tab keeps its own scroll position.
        let mut scroll = ScrollArea::vertical().id_salt(self.editor_id.with("scroll")).auto_shrink(false);
        if let Some(offset) = self.sync.drive_editor.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }

        let editor_margin =
            if self.settings.compact_ui { egui::Margin::symmetric(12, 6) } else { egui::Margin::symmetric(18, 14) };
        let Self { doc, highlight_cache, editor_id, scroll_to_cursor, find, showing_other, .. } = self;
        let output = scroll.show(ui, |ui| {
            let total = ui.available_width();
            let width = max_width.map_or(total, |m| total.min(m));
            let pad = ((total - width) / 2.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(pad);
                let mut called = false;
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let live;
                    let (matches_ref, current_ref) = if called
                        && find.open
                        && !find.query.is_empty()
                        && !*showing_other
                        && !highlight_cache.is_same_text(buf.as_str())
                    {
                        let char_matches = find::find_all(buf.as_str(), &find.query, find.case_sensitive);
                        let mut map = CharToByte::new(buf.as_str());
                        let bytes: Vec<Range<usize>> = char_matches.iter().map(|r| map.get(r.start)..map.get(r.end)).collect();
                        let cur = find.current.and_then(|i| bytes.get(i).cloned());
                        live = (bytes, cur);
                        (&live.0[..], live.1.as_ref())
                    } else {
                        (&match_bytes[..], current_bytes.as_ref())
                    };
                    called = true;
                    highlight_cache.layout(ui, buf.as_str(), font_size, wrap_width, dark, matches_ref, current_ref)
                };
                let min_height = ui.available_height().max(100.0);
                let out = TextEdit::multiline(&mut doc.text)
                    .id(*editor_id)
                    .font(FontId::monospace(font_size))
                    .hint_text("Start writing Markdown…")
                    .lock_focus(true)
                    .frame(egui::Frame::NONE.inner_margin(editor_margin))
                    .desired_width(width)
                    .min_size(vec2(width, min_height))
                    .layouter(&mut layouter)
                    .show(ui);
                // Use the stored cursor (not `out.cursor_range`, which is only set while the
                // editor has focus) so find results scroll into view while typing in the find bar.
                if *scroll_to_cursor && let Some(range) = out.state.cursor.char_range() {
                    let rect = out.galley.pos_from_cursor(range.primary).translate(out.galley_pos.to_vec2());
                    ui.scroll_to_rect(rect.expand(60.0), Some(Align::Center));
                    *scroll_to_cursor = false;
                }
                out
            })
            .inner
        });

        let out = output.inner;
        if out.response.changed() {
            self.doc.mark_changed();
        }
        // Where the text is in the scrolled content, to line it up with the preview.
        let content_top = output.inner_rect.top() - output.state.clamped_offset().y;
        self.sync.editor_layout = Some((out.galley.clone(), out.galley_pos.y - content_top));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.spelling_in_editor(ui, &out, output.inner_rect);
            self.spelling_menu(&ctx, &out.response);
            self.link_picker_ui(ui, &out);
            self.follow_link_in_editor(ui, &out);
        }
        if let Some(range) = out.cursor_range {
            let r = range.as_sorted_char_range();
            self.selection = r.start.0..r.end.0;
        }
        ScrollMetrics {
            offset: output.state.clamped_offset().y,
            max: (output.content_size.y - output.inner_rect.height()).max(0.0),
        }
    }

    /// The rendered Markdown preview.
    fn preview(&mut self, ui: &mut Ui, centered: bool) -> ScrollMetrics {
        let top_space = if self.settings.compact_ui { 6.0 } else { 14.0 };
        let mut scroll = ScrollArea::vertical().id_salt(self.editor_id.with("preview")).auto_shrink(false);
        if let Some(offset) = self.sync.drive_preview.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let image_base = platform::base_url_for(self.doc.path.as_deref());
        #[cfg(target_arch = "wasm32")]
        let image_base: Option<String> = None;

        // The document's blocks, drawn one by one so we know where each one is.
        if self.sync.blocks.as_ref().is_none_or(|(rev, ..)| *rev != self.doc.revision) {
            let (blocks, defs) = crate::preview_map::blocks(&self.doc.text);
            self.sync.blocks = Some((self.doc.revision, blocks, defs));
        }
        let (_, blocks, defs) = self.sync.blocks.take().unwrap_or_default();
        let prev_placed = std::mem::take(&mut self.sync.placed);
        let prev_placed_key = self.sync.placed_key.take();
        let mut placed = Vec::with_capacity(blocks.len());
        // A task-list checkbox ticked in the preview: (block bytes, new block text).
        let mut ticked: Option<(Range<usize>, String)> = None;
        let dark = ui.visuals().dark_mode;
        let ppp_bits = ui.ctx().pixels_per_point().to_bits();
        let mut measured_key = None;

        let output = scroll.show(ui, |ui| {
            let origin = ui.min_rect().top();
            let total = ui.available_width();
            let width = if centered { (total - 48.0).min(PREVIEW_MAX_WIDTH) } else { total - 40.0 }.max(120.0);
            let pad = ((total - width) / 2.0).max(0.0);
            let key = PlacedKey {
                revision: self.doc.revision,
                width_bits: width.to_bits(),
                compact_ui: self.settings.compact_ui,
                font_size_bits: self.settings.editor_font_size.to_bits(),
                dark,
                ppp_bits,
                image_base: image_base.clone(),
            };
            let can_virtualize = prev_placed_key.as_ref() == Some(&key) && prev_placed.len() == blocks.len();
            measured_key = Some(key);
            let clip = ui.clip_rect();
            let vis_top = clip.top() - origin;
            let vis_bottom = clip.bottom() - origin;
            let overscan = (vis_bottom - vis_top).max(400.0) * 0.5;
            let keep_top = vis_top - overscan;
            let keep_bottom = vis_bottom + overscan;

            ui.horizontal_top(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.add_space(top_space);
                    // Drawn on its own, a block doesn't get the blank line the viewer puts
                    // between blocks (headings bring their own space).
                    let block_gap = ui.text_style_height(&TextStyle::Body) * 0.8;
                    for (i, block) in blocks.iter().enumerate() {
                        let source = &self.doc.text[block.bytes.clone()];
                        if i > 0 && !source.starts_with('#') {
                            ui.add_space(block_gap);
                        }
                        if can_virtualize {
                            let prev = &prev_placed[i];
                            let height = (prev.bottom - prev.top).max(0.0);
                            let cur_top = ui.cursor().top() - origin;
                            if cur_top + height < keep_top || cur_top > keep_bottom {
                                let (_, rect) = ui.allocate_space(vec2(width, height));
                                placed.push(crate::preview_map::Placed {
                                    first_line: block.lines.start,
                                    end_line: block.lines.end,
                                    top: rect.top() - origin,
                                    bottom: rect.bottom() - origin,
                                });
                                continue;
                            }
                        }
                        // Reference-style links need the definitions, wherever they are.
                        let suffix = if !defs.is_empty() && source.contains('[') {
                            format!("\n\n{defs}")
                        } else {
                            String::new()
                        };
                        let mut text = if suffix.is_empty() {
                            source.to_owned()
                        } else {
                            format!("{source}{suffix}")
                        };
                        let mut viewer = CommonMarkViewer::new().max_image_width(Some(width as usize));
                        if let Some(base) = &image_base {
                            viewer = viewer.default_implicit_uri_scheme(base.clone());
                        }
                        let shown = ui.scope(|ui| viewer.show_mut(ui, &mut self.md_cache, &mut text));
                        if shown.inner.response.changed() {
                            // Ticking a checkbox can change byte length (e.g. tab-indented `-\t\t[ ]`).
                            let updated = text.strip_suffix(&suffix).unwrap_or(&text).to_owned();
                            ticked = Some((block.bytes.clone(), updated));
                        }
                        let rect = shown.response.rect;
                        placed.push(crate::preview_map::Placed {
                            first_line: block.lines.start,
                            end_line: block.lines.end,
                            top: rect.top() - origin,
                            bottom: rect.bottom() - origin,
                        });
                    }
                    if self.doc.text.trim().is_empty() {
                        ui.label(RichText::new("Nothing to preview yet. Start typing in the editor!").color(ui.visuals().weak_text_color()));
                    }
                    ui.add_space(60.0);
                });
            });
        });
        self.sync.blocks = Some((self.doc.revision, blocks, defs));
        self.sync.placed = placed;
        self.sync.placed_key = measured_key;
        if let Some((bytes, text)) = ticked {
            self.doc.text.replace_range(bytes, &text);
            self.doc.mark_changed();
        }

        // Double-click: show that place in the editor.
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary))
            && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
            && output.inner_rect.contains(pos)
        {
            let y = pos.y - output.inner_rect.top() + output.state.clamped_offset().y;
            if let Some(line) = crate::preview_map::line_for_y(&self.sync.placed, y) {
                self.show_line_in_editor(&ctx, line as usize);
            }
        }

        let metrics = ScrollMetrics {
            offset: output.state.clamped_offset().y,
            max: (output.content_size.y - output.inner_rect.height()).max(0.0),
        };
        self.sync.preview = metrics;
        self.sync.preview_rect = Some(output.inner_rect);
        metrics
    }

    /// Put the cursor at the start of `line` in the editor (showing the editor if needed).
    fn show_line_in_editor(&mut self, ctx: &egui::Context, line: usize) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        let at = self.line_start(line);
        self.select_in_editor(ctx, at..at, true);
        if let Some(pane) = self.undocked {
            // Bring the window with the editor to the front.
            let id = if pane == undock::Pane::Editor { undock::window_id() } else { egui::ViewportId::ROOT };
            ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
        }
    }

    /// Character index where `line` (0-based) starts.
    fn line_start(&mut self, line: usize) -> usize {
        let starts = self.line_starts();
        starts.get(line).copied().unwrap_or_else(|| starts.last().copied().unwrap_or(0))
    }

    /// Character index of the start of each line (cached per revision).
    fn line_starts(&mut self) -> &[usize] {
        if self.sync.line_starts.as_ref().is_none_or(|(rev, _)| *rev != self.doc.revision) {
            let mut starts = vec![0];
            starts.extend(self.doc.text.chars().enumerate().filter(|(_, c)| *c == '\n').map(|(i, _)| i + 1));
            self.sync.line_starts = Some((self.doc.revision, starts));
        }
        &self.sync.line_starts.as_ref().expect("just set").1
    }

    /// Where `line` (fractional) is in the editor's scrolled content.
    fn editor_y_for_line(&mut self, line: f32) -> Option<f32> {
        let (galley, top) = self.sync.editor_layout.clone()?;
        let index = line.max(0.0) as usize;
        let (a, b) = (self.line_start(index), self.line_start(index + 1));
        let ya = galley.pos_from_cursor(CCursor::new(a)).top();
        let yb = if b > a { galley.pos_from_cursor(CCursor::new(b)).top() } else { galley.rect.bottom() };
        Some(top + ya + (yb - ya) * line.fract())
    }

    /// Which line (fractional) is at `y` in the editor's scrolled content.
    fn editor_line_for_y(&mut self, y: f32) -> Option<f32> {
        let (galley, top) = self.sync.editor_layout.clone()?;
        let at = galley.cursor_from_pos(egui::vec2(0.0, (y - top).max(0.0))).index.0;
        let starts = self.line_starts();
        let line = starts.partition_point(|&s| s <= at).saturating_sub(1);
        let (a, b) = (starts[line], starts.get(line + 1).copied());
        let ya = galley.pos_from_cursor(CCursor::new(a)).top() + top;
        let yb = b.map_or(galley.rect.bottom() + top, |b| galley.pos_from_cursor(CCursor::new(b)).top() + top);
        let fraction = if yb > ya { ((y - ya) / (yb - ya)).clamp(0.0, 0.999) } else { 0.0 };
        Some(line as f32 + fraction)
    }

    /// Keep editor and preview scroll positions roughly in step (proportionally).
    fn sync_scroll(&mut self, ctx: &egui::Context, editor: ScrollMetrics, preview: ScrollMetrics) {
        if !self.settings.sync_scroll {
            self.sync.last = None;
            return;
        }
        let (last_e, last_p) = self.sync.last.unwrap_or((editor.offset, preview.offset));
        if self.sync.skip_detect {
            self.sync.skip_detect = false;
        } else if (editor.offset - last_e).abs() > 0.5 && editor.max > 0.0 {
            // The line at the top of the editor goes to the top of the preview.
            let target = self
                .editor_line_for_y(editor.offset)
                .and_then(|line| crate::preview_map::y_for_line(&self.sync.placed, line))
                .unwrap_or(editor.offset / editor.max * preview.max);
            self.sync.drive_preview = Some(target.clamp(0.0, preview.max));
            self.sync.skip_detect = true;
            ctx.request_repaint();
        } else if (preview.offset - last_p).abs() > 0.5 && preview.max > 0.0 {
            let target = crate::preview_map::line_for_y(&self.sync.placed, preview.offset)
                .and_then(|line| self.editor_y_for_line(line))
                .unwrap_or(preview.offset / preview.max * editor.max);
            self.sync.drive_editor = Some(target.clamp(0.0, editor.max));
            self.sync.skip_detect = true;
            ctx.request_repaint();
        }
        self.sync.last = Some((editor.offset, preview.offset));
    }

    /// Space around the editor and preview panes.
    fn pane_gap(&self) -> i8 {
        if self.settings.compact_ui { 4 } else { 8 }
    }

    /// The editor or the preview as a rounded pane on the window's background, filling the
    /// space left (with `margin` around it). Alone, the text can be kept in a narrow column
    /// (*Limit Line Width*); side by side it uses the pane's width.
    fn pane_ui(&mut self, ui: &mut Ui, pane: undock::Pane, margin: egui::Margin, header: bool) -> ScrollMetrics {
        let dark = ui.visuals().dark_mode;
        let fill = match (pane, dark) {
            (undock::Pane::Editor, true) => Color32::from_gray(24),
            (undock::Pane::Editor, false) => Color32::WHITE,
            (undock::Pane::Preview, true) => Color32::from_gray(31),
            (undock::Pane::Preview, false) => Color32::from_gray(252),
        };
        let alone = self.settings.view_mode != ViewMode::Split || self.undocked.is_some();
        let limit = alone && self.settings.limit_line_width;
        egui::Frame::new()
            .fill(fill)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(PANE_RADIUS)
            // A little room so the scroll bar stays clear of the rounded corners.
            .inner_margin(egui::Margin { left: 1, right: 3, top: 4, bottom: 4 })
            .outer_margin(margin)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if header {
                    self.pane_header(ui, pane);
                }
                match pane {
                    undock::Pane::Editor => self.editor(ui, limit.then_some(EDITOR_MAX_WIDTH)),
                    undock::Pane::Preview => self.preview(ui, limit),
                }
            })
            .inner
    }

    /// The editor and the preview: one of them, both side by side, or one here and the other
    /// in a window of its own (undocked).
    fn content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.pane_headers.clear();
        let gap = self.pane_gap();
        if let Some(pane) = self.undocked {
            self.undocked_content(ui, pane);
            return;
        }
        match self.settings.view_mode {
            ViewMode::Editor => {
                self.pane_ui(ui, undock::Pane::Editor, egui::Margin::same(gap), true);
            }
            ViewMode::Preview => {
                self.pane_ui(ui, undock::Pane::Preview, egui::Margin::same(gap), true);
            }
            ViewMode::Split => {
                let available = ui.available_width();
                let half = gap / 2;
                let editor_metrics = egui::Panel::left(self.editor_id.with("editor-pane"))
                    .resizable(true)
                    .default_size(available / 2.0)
                    .size_range(220.0..=(available - 220.0).max(240.0))
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        let margin = egui::Margin { left: gap, right: half, top: gap, bottom: gap };
                        self.pane_ui(ui, undock::Pane::Editor, margin, true)
                    })
                    .inner;
                let preview_metrics = egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        let margin = egui::Margin { left: gap - half, right: gap, top: gap, bottom: gap };
                        self.pane_ui(ui, undock::Pane::Preview, margin, true)
                    })
                    .inner;
                self.sync_scroll(&ctx, editor_metrics, preview_metrics);
            }
        }
    }

    // -----------------------------------------------------------------------
    // UI: dialogs
    // -----------------------------------------------------------------------

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.pending.clone() {
            let doc_name = self
                .tabs
                .iter()
                .enumerate()
                .find(|(_, t)| t.uid == pending.uid)
                .map(|(i, t)| if i == self.active { self.doc.name.as_str() } else { t.doc.name.as_str() })
                .unwrap_or(self.doc.name.as_str())
                .to_owned();
            let mut choice: Option<UnsavedChoice> = None;
            let modal = egui::Modal::new(Id::unique("unsaved-changes")).frame(dialog_frame(ctx)).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Save changes?");
                ui.add_space(4.0);
                ui.label(format!("“{doc_name}” has unsaved changes. Do you want to save them first?"));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let save_label = if IS_WEB { "Download" } else { "Save" };
                    if ui.add(egui::Button::new(RichText::new(save_label).strong())).clicked() {
                        choice = Some(UnsavedChoice::Save);
                    }
                    if ui.button("Don't save").clicked() {
                        choice = Some(UnsavedChoice::DontSave);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            choice = Some(UnsavedChoice::Cancel);
                        }
                    });
                });
            });
            if modal.should_close() && choice.is_none() {
                choice = Some(UnsavedChoice::Cancel);
            }
            if let Some(choice) = choice {
                self.answer_unsaved(ctx, choice);
            }
        }

        if let Some(mut name) = self.rename.take() {
            let mut keep_open = true;
            egui::Modal::new(Id::unique("rename")).frame(dialog_frame(ctx)).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading("Rename document");
                let resp = ui.text_edit_singleline(&mut name);
                resp.request_focus();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.button("Rename").clicked() || enter {
                        let trimmed = name.trim();
                        if !trimmed.is_empty() {
                            self.doc.name =
                                if trimmed.contains('.') { trimmed.to_owned() } else { format!("{trimmed}.md") };
                        }
                        keep_open = false;
                    }
                    if ui.button("Cancel").clicked() {
                        keep_open = false;
                    }
                });
            });
            if keep_open && !ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.rename = Some(name);
            }
        }

        let mut show = self.show_cheatsheet;
        egui::Window::new("Markdown cheat sheet")
            .open(&mut show)
            .default_size([460.0, 560.0])
            .vscroll(true)
            .show(ctx, |ui| {
                CommonMarkViewer::new().show(ui, &mut self.help_cache, samples::CHEATSHEET);
            });
        self.show_cheatsheet = show;

        let mut show = self.show_about;
        egui::Window::new("About dotMDpad")
            .open(&mut show)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading(RichText::new("dotMDpad").strong());
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(6.0);
                    ui.label("A friendly Markdown viewer and editor.");
                    ui.label("Runs on Windows, Linux, macOS and the web.");
                    ui.add_space(6.0);
                    ui.hyperlink_to("Markdown guide", "https://commonmark.org/help/");
                    ui.add_space(4.0);
                    ui.label(RichText::new("Built with Rust and egui").small().color(ui.visuals().weak_text_color()));
                });
            });
        self.show_about = show;
    }
}

impl eframe::App for DotMdPadApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Opened { name, path, bytes } => {
                    self.open_in_tab(ctx, Document::from_bytes(name.clone(), path, &bytes));
                    self.notify(ctx, format!("Opened {name}"));
                }
                Msg::Info(text) => self.notify(ctx, text),
                Msg::Error(e) => self.notify_error(ctx, e),
                #[cfg(windows)]
                Msg::Preview(m) => self.preview_msg(ctx, m),
                #[cfg(not(windows))]
                Msg::Preview(_) => {}
                #[cfg(not(target_arch = "wasm32"))]
                Msg::OpenFiles(files) => {
                    if self.has_modal_open() {
                        self.deferred_open_files.extend(files);
                    } else {
                        self.open_files(ctx, files);
                    }
                }
                #[cfg(target_arch = "wasm32")]
                Msg::OpenFiles(_) => {}
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if !self.has_modal_open() && !self.allow_close && !self.deferred_open_files.is_empty() {
            let files = std::mem::take(&mut self.deferred_open_files);
            self.open_files(ctx, files);
        }

        // Ask before closing the window with unsaved changes (in any tab).
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.tab_docs().any(Document::is_dirty)
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.pending.is_none() {
                self.perform(ctx, Action::Quit);
            }
        }

        // Pasted and dropped images are added to the document; other dropped files are opened
        // (ignored while a modal dialog is active so they cannot switch tabs underneath it).
        if !self.has_modal_open() {
            #[cfg(not(target_arch = "wasm32"))]
            let dropped = self.take_new_images(ctx);
            #[cfg(target_arch = "wasm32")]
            let dropped = ctx.input(|i| i.raw.dropped_files.clone());
            for file in dropped {
                self.request(ctx, Action::OpenDropped(file));
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.disk_tick(ctx);
            self.folder_tick(ctx);
            self.spelling_tick(ctx);
        }
        self.fix_pair();
    }

    fn on_exit(&mut self) {
        // A normal exit: unsaved changes were saved or deliberately discarded.
        #[cfg(not(target_arch = "wasm32"))]
        self.disk.finish();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcuts(&ctx);

        let compact = self.settings.compact_ui;
        if !compact {
            egui::Panel::top("menu-bar").show(ui, |ui| self.menu_bar(ui));
        }
        let (toolbar_margin, status_margin) = if compact {
            (egui::Margin::symmetric(4, 2), egui::Margin::symmetric(8, 1))
        } else {
            (egui::Margin::symmetric(8, 5), egui::Margin::symmetric(10, 4))
        };
        egui::Panel::top("toolbar")
            .frame(egui::Frame::side_top_panel(&ctx.global_style()).inner_margin(toolbar_margin))
            .show(ui, |ui| {
                #[cfg(not(target_arch = "wasm32"))]
                if compact && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        Self::window_controls(ui);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| self.toolbar(ui));
                    });
                    return;
                }
                self.toolbar(ui);
            });
        let tab_margin = if compact { egui::Margin::symmetric(4, 1) } else { egui::Margin::symmetric(8, 3) };
        egui::Panel::top("tab-bar")
            .frame(egui::Frame::side_top_panel(&ctx.global_style()).inner_margin(tab_margin))
            .show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status-bar")
            .frame(egui::Frame::side_top_panel(&ctx.global_style()).inner_margin(status_margin))
            .show(ui, |ui| self.status_bar(ui));
        #[cfg(not(target_arch = "wasm32"))]
        if self.folder_visible() {
            egui::Panel::left("folder")
                .resizable(true)
                .default_size(240.0)
                .size_range(150.0..=520.0)
                .show(ui, |ui| self.folder_panel(ui));
        }
        if self.settings.show_outline {
            egui::Panel::left("outline")
                .resizable(true)
                .default_size(220.0)
                .size_range(140.0..=420.0)
                .show(ui, |ui| self.outline_panel(ui));
        }
        // The window background shows in the gaps around the rounded panes.
        let backdrop = egui::Frame::new().fill(ctx.global_style().visuals.panel_fill);
        egui::CentralPanel::default().frame(backdrop).show(ui, |ui| {
            if self.pair.is_some() {
                self.pair_content(ui);
                return;
            }
            // The find bar goes with the editor, wherever that is.
            if self.find.open && self.undocked != Some(undock::Pane::Editor) {
                self.find_bar(ui);
            }
            self.content(ui);
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.open_editor_link(&ctx);

        // Hint while dragging a file over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop-hint")));
            let rect = ctx.content_rect();
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(160));
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if IS_WEB { "Drop a Markdown file to open it" } else { "Drop a Markdown file to open it, or images to add them" },
                FontId::proportional(24.0),
                Color32::WHITE,
            );
        }

        self.dialogs(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.disk_dialogs(&ctx);
        #[cfg(windows)]
        self.print_preview_ui(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.history_ui(&ctx);
            self.folder_dialogs(&ctx);
            self.personal_dictionary_ui(&ctx);
            self.languages_ui(&ctx);
            self.open_file_dialog(&ctx);
            self.open_preview_links(&ctx);
        }
        #[cfg(target_arch = "wasm32")]
        filter_web_preview_links(&ctx);
        #[cfg(windows)]
        self.install_ui(&ctx);
        self.update_title(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let mut settings = self.settings.clone();
        if IS_WEB {
            // The browser has no files: keep every tab's text.
            settings.draft = None;
            settings.drafts = self
                .tab_docs()
                .map(|d| crate::settings::Draft { name: d.name.clone(), text: d.text.clone() })
                .collect();
            settings.active_draft = self.active;
        } else {
            // Reopen the same files next time.
            let files: Vec<(usize, &std::path::PathBuf)> =
                self.tab_docs().enumerate().filter_map(|(i, d)| d.path.as_ref().map(|p| (i, p))).collect();
            settings.active_file = files.iter().position(|(i, _)| *i == self.active).unwrap_or(0);
            settings.open_files = files.into_iter().map(|(_, p)| p.clone()).collect();
        }
        eframe::set_value(storage, Settings::STORAGE_KEY, &settings);
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(if IS_WEB { 3 } else { 30 })
    }

    #[cfg(target_arch = "wasm32")]
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(&mut *self)
    }
}

#[cfg(target_arch = "wasm32")]
fn filter_web_preview_links(ctx: &egui::Context) {
    ctx.output_mut(|o| {
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(open) => {
                let u = open.url.trim();
                let before = u.split(['/', '?', '#']).next().unwrap_or_default();
                !u.bytes().any(|b| b < 0x20 || b == 0x7f)
                    && before.split_once(':').is_some_and(|(s, _)| {
                        s.eq_ignore_ascii_case("http")
                            || s.eq_ignore_ascii_case("https")
                            || s.eq_ignore_ascii_case("mailto")
                    })
            }
            _ => true,
        });
    });
}

/// The clipboard's HTML (copied from a web page, Word, Google Docs…) as Markdown, if that
/// keeps something its plain text `plain` would lose.
#[cfg(not(target_arch = "wasm32"))]
fn clipboard_markdown(plain: &str) -> Option<String> {
    let html = arboard::Clipboard::new().ok()?.get().html().ok()?;
    crate::html_to_md::convert_paste(&html, plain)
}

/// The frame used for modal dialogs: the popup look with roomier padding.
fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(18))
}

/// A toolbar button with a tooltip.
fn tool_button(ui: &mut Ui, label: impl Into<egui::WidgetText>, tip: impl Into<egui::WidgetText>) -> egui::Response {
    // Sized from the current style, so it shrinks in compact mode (30×26 normally, 26×22 compact).
    let h = ui.spacing().interact_size.y;
    ui.add(egui::Button::new(label).min_size(vec2(h + 6.0, h + 2.0))).on_hover_text(tip)
}

fn welcome_document() -> Document {
    let mut doc = Document::new_untitled(samples::WELCOME.to_owned());
    doc.name = "Welcome.md".to_owned();
    doc
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn file_name_of(path: &std::path::Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Converts increasing character indices to byte offsets in one pass.
struct CharToByte<'a> {
    iter: std::iter::Peekable<std::str::CharIndices<'a>>,
    len: usize,
    char_pos: usize,
    byte_pos: usize,
}

impl<'a> CharToByte<'a> {
    fn new(text: &'a str) -> Self {
        Self { iter: text.char_indices().peekable(), len: text.len(), char_pos: 0, byte_pos: 0 }
    }

    /// Byte offset of character `idx`. Indices must be non-decreasing between calls.
    fn get(&mut self, idx: usize) -> usize {
        while self.char_pos < idx {
            self.iter.next();
            self.char_pos += 1;
        }
        self.byte_pos = self.iter.peek().map_or(self.len, |&(b, _)| b);
        self.byte_pos
    }
}

#[cfg(test)]
mod tests {
    use super::CharToByte;

    #[test]
    fn char_to_byte_mapper() {
        let text = "aæb€c";
        let mut m = CharToByte::new(text);
        assert_eq!(m.get(0), 0);
        assert_eq!(m.get(1), 1);
        assert_eq!(m.get(2), 3);
        assert_eq!(m.get(4), 7);
        assert_eq!(m.get(5), 8);
        assert_eq!(m.get(9), 8);
    }

    /// Every symbol in the UI's text (icons, arrows, quotes) must be in the bundled fonts, or it
    /// shows as an empty box.
    #[test]
    fn ui_symbols_have_glyphs() {
        let sources = [
            include_str!("app.rs"),
            include_str!("app/tabs.rs"),
            include_str!("app/disk.rs"),
            include_str!("app/folder.rs"),
            include_str!("app/spelling.rs"),
            include_str!("app/history_view.rs"),
            include_str!("app/install_ui.rs"),
            include_str!("app/print_preview.rs"),
            include_str!("app/undock.rs"),
        ];
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let mut missing = std::collections::BTreeSet::new();
        for line in sources.iter().flat_map(|s| s.lines()).filter(|l| !l.trim_start().starts_with("//")) {
            // Only what is inside string literals.
            for (i, part) in line.split('"').enumerate() {
                if i % 2 == 1 {
                    for c in part.chars().filter(|c| !c.is_ascii()) {
                        if !ctx.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.0), c)) {
                            missing.insert(c);
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "no glyph for: {missing:?}");
    }
}
