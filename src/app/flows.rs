//! App-level tests: the real app (logic and UI code), run frame by frame without a window,
//! on real files in a temporary folder.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::App as _;

use super::*;

struct Harness {
    app: DotMdPadApp,
    ctx: egui::Context,
    frame: eframe::Frame,
    time: f64,
    dir: PathBuf,
    /// Leave the folder for a second app start (crash and session tests).
    keep_dir: bool,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if !self.keep_dir {
            // The app's own clean-up (recovery files) runs after this; that's fine.
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// A fresh, empty folder for one test.
fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotmdpad-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(auto_save: bool) -> Settings {
    Settings { auto_save, seen_welcome: true, ..Settings::default() }
}

impl Harness {
    /// Start the app in `dir`, which is also its data folder (crash-recovery copies go to
    /// `dir/recovery`, versions to `dir/history`).
    fn start(dir: PathBuf, settings: Settings, open: Option<&str>) -> Self {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let files = open.map(|n| dir.join(n)).into_iter().collect();
        let app = DotMdPadApp::with_options(&cc, files, settings, Some(dir.clone()));
        let mut h = Self { app, ctx, frame: eframe::Frame::_new_kittest(), time: 0.0, dir, keep_dir: false };
        h.step(0.0);
        h
    }

    fn new(name: &str, auto_save: bool) -> Self {
        Self::start(test_dir(name), settings(auto_save), None)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    /// Run one frame, `dt` seconds after the previous one.
    fn step(&mut self, dt: f64) {
        self.step_with(dt, Vec::new());
    }

    /// Run one frame with these input events (mouse, keys).
    fn step_with(&mut self, dt: f64, events: Vec<egui::Event>) {
        self.time += dt;
        // A normal window size, so long documents scroll.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 700.0));
        let raw = egui::RawInput { time: Some(self.time), events, screen_rect: Some(screen), ..Default::default() };
        let Self { app, ctx, frame, .. } = self;
        let mut output = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx(), frame);
            app.ui(ui, frame);
        });
        // There is no GPU to upload font textures to.
        output.textures_delta.clear();
    }

    /// Let `seconds` pass (ten frames per second).
    fn wait(&mut self, seconds: f64) {
        for _ in 0..(seconds * 10.0).round() as usize {
            self.step(0.1);
        }
    }

    fn open(&mut self, name: &str) {
        let ctx = self.ctx.clone();
        self.app.open_path(&ctx, self.path(name));
        self.step(0.0);
    }

    /// Type at the end of the active document.
    fn type_text(&mut self, text: &str) {
        self.app.doc.text.push_str(text);
        self.app.doc.mark_changed();
        self.step(0.0);
    }

    fn activate(&mut self, index: usize) {
        let ctx = self.ctx.clone();
        self.app.activate(&ctx, index);
        self.step(0.0);
    }

    fn tab_names(&self) -> Vec<String> {
        self.app.tab_docs().map(|d| d.name.clone()).collect()
    }

    fn texts(&self) -> Vec<String> {
        self.app.tab_docs().map(|d| d.text.clone()).collect()
    }
}

// ---------------------------------------------------------------------------
// Preview images
// ---------------------------------------------------------------------------

#[test]
fn preview_loads_svg_images_over_http() {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let h = Harness::new("remote-svg-preview", false);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let uri = format!("http://{}/image.svg", listener.local_addr().unwrap());
    let load = || h.ctx.try_load_image(&uri, egui::load::SizeHint::default());
    assert!(matches!(load().unwrap(), egui::load::ImagePoll::Pending { .. }));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("No image request was received: {e}"),
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    for line in BufReader::new(&socket).lines() {
        if line.unwrap().is_empty() {
            break;
        }
    }
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="3"><rect width="4" height="3"/></svg>"#;
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{svg}", svg.len()).unwrap();
    drop(socket);

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let egui::load::ImagePoll::Ready { image } = load().unwrap() {
            assert_eq!(image.size, [4, 3]);
            break;
        }
        assert!(Instant::now() < deadline, "the preview image did not finish loading");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---------------------------------------------------------------------------
// Window chrome
// ---------------------------------------------------------------------------

#[test]
fn desktop_window_starts_compact_and_switches_decorations_with_mode() {
    use egui_kittest::kittest::Queryable as _;

    let mut harness = egui_kittest::Harness::builder()
        .with_size([1100.0, 700.0])
        .with_accessibility_check(false)
        .build_eframe(|cc| DotMdPadApp::with_options(cc, Vec::new(), settings(false), None));
    let decorations = |output: &egui::FullOutput, enabled| {
        output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&ViewportCommand::Decorations(enabled))
    };

    harness.get_by_label("Close window");
    harness.get_by_label("☰").click();
    harness.run();
    harness.get_by_label("View").hover();
    harness.run();
    harness.get_by_label("Compact mode").click();
    harness.step();
    assert!(decorations(harness.output(), true));
    harness.run();
    assert!(harness.query_by_label("Close window").is_none());

    harness.get_by_label("View").click();
    harness.run();
    harness.get_by_label("Compact mode").click();
    harness.step();
    assert!(decorations(harness.output(), false));
    harness.run();
    harness.get_by_label("Close window");
}

// ---------------------------------------------------------------------------
// Auto-save, outside changes, deleted files
// ---------------------------------------------------------------------------

#[test]
fn auto_save_writes_the_file_after_a_pause() {
    let mut h = Harness::new("autosave", true);
    h.write("a.md", "hello");
    h.open("a.md");
    h.type_text(" world");
    h.wait(1.0);
    assert_eq!(h.read("a.md"), "hello", "not while still typing");
    h.wait(1.0);
    assert_eq!(h.read("a.md"), "hello world");
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn without_auto_save_the_file_is_left_alone_but_a_recovery_copy_is_kept() {
    let mut h = Harness::new("no-autosave", false);
    h.write("a.md", "hello");
    h.open("a.md");
    h.type_text(" world");
    h.wait(3.0);
    assert_eq!(h.read("a.md"), "hello");
    assert!(h.app.doc.is_dirty());
    let copies: Vec<String> = std::fs::read_dir(h.path("recovery"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(copies.iter().any(|c| c.ends_with("hello world")), "{copies:?}");
}

#[test]
fn outside_changes_are_reloaded() {
    let mut h = Harness::new("reload", true);
    h.write("a.md", "first");
    h.open("a.md");
    h.write("a.md", "changed by another program");
    h.wait(1.2);
    assert_eq!(h.app.doc.text, "changed by another program");
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn outside_changes_during_unsaved_edits_are_never_overwritten() {
    let mut h = Harness::new("conflict", true);
    h.write("a.md", "v1");
    h.open("a.md");
    h.type_text(" mine");
    h.write("a.md", "theirs");
    h.wait(3.0);
    assert_eq!(h.read("a.md"), "theirs", "auto-save must not overwrite the other program's version");
    assert_eq!(h.app.doc.text, "v1 mine");
    assert!(h.app.disk.doc.conflict.is_some(), "the user is asked");

    // "Keep my version": the document stays unsaved, and auto-save then saves it.
    let ctx = h.ctx.clone();
    h.app.resolve_conflict(&ctx, false);
    assert!(h.app.doc.is_dirty());
    h.wait(2.0);
    assert_eq!(h.read("a.md"), "v1 mine");
}

#[test]
fn reload_from_disk_takes_the_latest_version_and_discards_recovery_immediately() {
    let dir = test_dir("conflict-reload");
    let mut h = Harness::start(dir.clone(), settings(false), None);
    h.write("a.md", "v1");
    h.open("a.md");
    h.type_text(" mine");
    h.write("a.md", "theirs");
    h.wait(3.0);
    assert!(h.app.disk.doc.conflict.is_some());
    h.write("a.md", "latest outside edit");
    let ctx = h.ctx.clone();
    h.app.resolve_conflict(&ctx, true);
    assert_eq!(h.app.doc.text, "latest outside edit");
    assert!(!h.app.doc.is_dirty());
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let h = Harness::start(dir, settings(false), Some("a.md"));
    assert_eq!(h.texts(), ["latest outside edit"]);
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn a_failed_conflict_reload_preserves_the_draft() {
    let mut h = Harness::new("conflict-reload-failure", true);
    h.write("a.md", "v1");
    h.open("a.md");
    h.type_text(" mine");
    h.write("a.md", "theirs");
    h.wait(3.0);
    assert!(h.app.disk.doc.conflict.is_some());
    std::fs::remove_file(h.path("a.md")).unwrap();

    let ctx = h.ctx.clone();
    h.app.resolve_conflict(&ctx, true);
    assert_eq!(h.app.doc.text, "v1 mine");
    assert!(h.app.doc.is_dirty());
    assert!(h.app.disk.doc.conflict.is_some());
    h.wait(3.0);
    assert!(!h.path("a.md").exists());
}

#[test]
fn escaping_a_file_conflict_does_not_authorize_autosave() {
    let mut h = Harness::new("conflict-escape", true);
    h.write("a.md", "original");
    h.open("a.md");
    h.type_text(" unsaved");
    std::fs::rename(h.path("a.md"), h.path("moved.md")).unwrap();
    h.write("a.md", "replacement");
    h.wait(2.0);
    assert!(h.app.has_modal_open());

    h.step_with(0.1, vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    h.wait(3.0);
    assert!(!h.app.has_modal_open());
    assert_eq!(h.read("a.md"), "replacement");
    assert_eq!(h.app.doc.text, "original unsaved");
    assert!(h.app.doc.is_dirty());

    let ctx = h.ctx.clone();
    assert!(!h.app.save(&ctx));
    assert!(h.app.has_modal_open(), "saving should reopen the unresolved conflict");
    assert_eq!(h.read("a.md"), "replacement");
}

#[test]
fn a_deleted_file_is_not_brought_back_by_auto_save() {
    let mut h = Harness::new("deleted", true);
    h.write("a.md", "keep me");
    h.open("a.md");
    std::fs::remove_file(h.path("a.md")).unwrap();
    h.wait(1.2);
    assert!(h.app.doc.is_dirty(), "the text is now only in dotMDpad");
    h.type_text("!");
    h.wait(3.0);
    assert!(!h.path("a.md").exists(), "moved or deleted on purpose elsewhere: only an explicit save recreates it");
    let ctx = h.ctx.clone();
    assert!(h.app.save(&ctx));
    assert_eq!(h.read("a.md"), "keep me!");
}

#[test]
fn manual_save_checks_the_file_before_the_watcher_polls() {
    let mut h = Harness::new("manual-save-conflict", false);
    h.write("a.md", "original");
    h.open("a.md");
    h.type_text(" unsaved");
    h.write("a.md", "outside edit");
    assert!(h.app.disk.doc.conflict.is_none());

    let ctx = h.ctx.clone();
    assert!(!h.app.save(&ctx));
    assert_eq!(h.read("a.md"), "outside edit");
    assert!(h.app.disk.doc.conflict.is_some());

    h.app.resolve_conflict(&ctx, false);
    assert!(h.app.save(&ctx));
    assert_eq!(h.read("a.md"), "original unsaved");
}

#[test]
fn closed_note_link_update_skips_a_file_changed_since_it_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.md");
    let history = crate::history::History::new(dir.path().join("history"));
    std::fs::write(&path, "[note](old.md)").unwrap();
    let (original, identity) = disk::read_document_file(&path).unwrap();
    std::fs::write(&path, "[note](newer.md)").unwrap();

    let mut doc = Document::from_bytes("a.md".into(), Some(path.clone()), &original);
    doc.text = "[note](new.md)".into();
    let result = disk::write_file_if_unchanged(Some(&history), &path, &doc, &original, identity).unwrap();
    assert!(!result);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "[note](newer.md)");
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

#[test]
fn files_open_in_tabs_and_the_empty_first_tab_is_reused() {
    let mut h = Harness::new("tabs-open", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    assert_eq!(h.tab_names(), ["a.md", "b.md"]);
    assert_eq!(h.app.active, 1);
    // Opening a file that is already open switches to its tab.
    h.open("a.md");
    assert_eq!(h.tab_names().len(), 2);
    assert_eq!(h.app.active, 0);
    assert_eq!(h.app.doc.text, "A");
}

#[test]
fn each_tab_keeps_its_own_text_and_unsaved_state() {
    let mut h = Harness::new("tabs-state", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    h.activate(0);
    h.type_text(" edited");
    h.activate(1);
    assert_eq!(h.app.doc.text, "B");
    assert!(!h.app.doc.is_dirty());
    h.activate(0);
    assert_eq!(h.app.doc.text, "A edited");
    assert!(h.app.doc.is_dirty());
    assert_eq!(h.texts(), ["A edited", "B"]);
}

#[test]
fn new_tabs_and_switching_with_the_keyboard_order() {
    let mut h = Harness::new("tabs-cycle", false);
    let ctx = h.ctx.clone();
    h.type_text("first");
    h.app.request(&ctx, Action::New);
    h.type_text("second");
    h.app.request(&ctx, Action::New);
    assert_eq!(h.app.tabs.len(), 3);
    h.app.cycle_tabs(&ctx, 1);
    assert_eq!(h.app.active, 0, "wraps around");
    h.app.cycle_tabs(&ctx, -1);
    assert_eq!(h.app.active, 2);
    h.app.cycle_tabs(&ctx, -1);
    assert_eq!(h.app.doc.text, "second");
}

#[test]
fn closing_a_tab_with_unsaved_changes_asks_first() {
    let mut h = Harness::new("tabs-close", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    h.type_text("!");
    let ctx = h.ctx.clone();
    h.app.request(&ctx, Action::CloseTab);
    assert!(matches!(h.app.pending, Some(Pending { action: Action::CloseTab, .. })), "asks");
    h.app.answer_unsaved(&ctx, UnsavedChoice::Cancel);
    assert_eq!(h.app.tabs.len(), 2);
    h.app.request(&ctx, Action::CloseTab);
    h.app.answer_unsaved(&ctx, UnsavedChoice::DontSave);
    assert_eq!(h.tab_names(), ["a.md"]);
    assert_eq!(h.read("b.md"), "B");
    // A tab without changes closes straight away; the last one leaves an empty tab.
    h.app.request(&ctx, Action::CloseTab);
    assert!(h.app.pending.is_none());
    assert_eq!(h.tab_names(), [crate::document::UNTITLED]);
    assert!(h.app.doc.text.is_empty());
}

#[test]
fn saving_from_the_close_question_saves_then_closes() {
    let mut h = Harness::new("tabs-close-save", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    h.type_text("!");
    let ctx = h.ctx.clone();
    h.app.request(&ctx, Action::CloseTab);
    h.app.answer_unsaved(&ctx, UnsavedChoice::Save);
    assert_eq!(h.read("b.md"), "B!");
    assert_eq!(h.tab_names(), ["a.md"]);
}

#[test]
fn quitting_asks_about_each_unsaved_tab_in_turn() {
    let mut h = Harness::new("tabs-quit", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.write("c.md", "C");
    h.open("a.md");
    h.type_text("1");
    h.open("b.md");
    h.open("c.md");
    h.type_text("3");
    let ctx = h.ctx.clone();
    h.app.perform(&ctx, Action::Quit);
    assert_eq!((h.app.active, h.app.allow_close), (0, false), "first unsaved tab: a.md");
    assert!(matches!(h.app.pending, Some(Pending { action: Action::Quit, .. })));
    h.app.answer_unsaved(&ctx, UnsavedChoice::DontSave);
    assert_eq!(h.app.active, 2, "then c.md (b.md has no changes)");
    h.app.answer_unsaved(&ctx, UnsavedChoice::Save);
    assert!(h.app.allow_close, "all answered: the window may close");
    assert_eq!(h.read("a.md"), "A");
    assert_eq!(h.read("c.md"), "C3");
}

/// Four saved files open in tabs a, b, c, d (no auto-save).
fn four_tabs(name: &str) -> Harness {
    let mut h = Harness::new(name, false);
    for n in ["a", "b", "c", "d"] {
        h.write(&format!("{n}.md"), n);
        h.open(&format!("{n}.md"));
    }
    h
}

#[test]
fn moving_tabs_keeps_the_right_tab_active() {
    let mut h = four_tabs("tabs-move");
    h.activate(1); // b
    h.app.move_tab(1, 3);
    assert_eq!(h.tab_names(), ["a.md", "c.md", "d.md", "b.md"]);
    assert_eq!((h.app.active, h.app.doc.name.as_str()), (3, "b.md"), "the moved tab stays active");
    h.app.move_tab(0, 2); // a moves past c and d; b is still active
    assert_eq!(h.tab_names(), ["c.md", "d.md", "a.md", "b.md"]);
    assert_eq!(h.app.doc.name, "b.md");
    h.app.move_tab(3, 0);
    assert_eq!(h.tab_names(), ["b.md", "c.md", "d.md", "a.md"]);
    assert_eq!(h.app.active, 0);
    h.step(0.0);
    assert_eq!(h.texts(), ["b", "c", "d", "a"], "documents moved with their tabs");
}

#[test]
fn close_others_asks_about_each_unsaved_tab_and_keeps_the_chosen_one() {
    let mut h = four_tabs("tabs-close-others");
    h.activate(0);
    h.type_text("1");
    h.activate(3);
    h.type_text("4");
    let ctx = h.ctx.clone();
    h.app.run_tab_command(&ctx, tabs::TabCommand::CloseOthers(2)); // keep c
    assert_eq!(h.app.doc.name, "a.md", "asks about a first");
    h.app.answer_unsaved(&ctx, UnsavedChoice::DontSave);
    assert_eq!(h.app.doc.name, "d.md", "b had no changes and closed quietly; now d");
    h.app.answer_unsaved(&ctx, UnsavedChoice::Save);
    assert_eq!(h.tab_names(), ["c.md"]);
    assert_eq!(h.read("d.md"), "d4");
    assert_eq!(h.read("a.md"), "a");
}

#[test]
fn cancel_stops_closing_the_remaining_tabs() {
    let mut h = four_tabs("tabs-close-cancel");
    h.activate(1);
    h.type_text("!");
    let ctx = h.ctx.clone();
    h.app.run_tab_command(&ctx, tabs::TabCommand::CloseAll);
    assert_eq!(h.app.doc.name, "b.md");
    h.app.answer_unsaved(&ctx, UnsavedChoice::Cancel);
    assert_eq!(h.tab_names(), ["b.md", "c.md", "d.md"], "a was closed, b kept, nothing after it touched");
    assert!(h.app.close_queue.is_empty());
}

#[test]
fn close_tabs_to_the_right_then_show_the_tab_clicked() {
    let mut h = four_tabs("tabs-close-right");
    let ctx = h.ctx.clone();
    h.app.run_tab_command(&ctx, tabs::TabCommand::CloseToTheRight(1));
    assert_eq!(h.tab_names(), ["a.md", "b.md"]);
    assert_eq!(h.app.doc.name, "b.md");
}

#[test]
fn closed_tabs_can_be_reopened_most_recent_first() {
    let mut h = four_tabs("tabs-reopen");
    let ctx = h.ctx.clone();
    h.app.close_tab(&ctx, 1); // b
    h.app.close_tab(&ctx, 2); // d (now at index 2)
    assert_eq!(h.tab_names(), ["a.md", "c.md"]);
    assert!(h.app.can_reopen_tab());
    h.app.reopen_closed_tab(&ctx);
    h.app.reopen_closed_tab(&ctx);
    assert_eq!(h.tab_names().len(), 4);
    assert!(h.tab_names().contains(&"b.md".to_owned()) && h.tab_names().contains(&"d.md".to_owned()));
    assert_eq!(h.app.doc.name, "b.md", "d came back first, then b");
    assert!(!h.app.can_reopen_tab());
}

#[test]
fn closing_a_background_tab_keeps_the_current_one_visible() {
    let mut h = four_tabs("tabs-close-background");
    h.activate(2); // c
    let ctx = h.ctx.clone();
    h.app.close_tab(&ctx, 0);
    assert_eq!(h.tab_names(), ["b.md", "c.md", "d.md"]);
    assert_eq!(h.app.doc.name, "c.md");
}

#[test]
fn background_tabs_are_auto_saved_and_reloaded_too() {
    let mut h = Harness::new("tabs-background", true);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    h.activate(0);
    h.type_text(" edited");
    h.activate(1);
    h.wait(2.0);
    assert_eq!(h.read("a.md"), "A edited", "saved while in the background");
    h.write("a.md", "A from elsewhere");
    h.wait(1.2);
    assert_eq!(h.texts()[0], "A from elsewhere", "reloaded while in the background");
    assert_eq!(h.app.doc.text, "B", "the visible tab is untouched");
}

#[test]
fn unsaved_tabs_come_back_after_a_crash() {
    let dir = test_dir("tabs-crash");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), Some("a.md"));
    h.type_text(" unsaved");
    let ctx = h.ctx.clone();
    h.app.request(&ctx, Action::New);
    h.type_text("a new draft");
    h.wait(3.0);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let h = Harness::start(dir, settings(false), None);
    assert_eq!(h.tab_names(), ["a.md", crate::document::UNTITLED]);
    assert_eq!(h.texts(), ["A unsaved", "a new draft"]);
    assert!(h.app.tab_docs().all(Document::is_dirty));
    assert_eq!(h.read("a.md"), "A", "the file itself is untouched until saved");
}

/// In-memory settings storage, like eframe's.
#[derive(Default)]
struct MemoryStorage(HashMap<String, String>);

impl eframe::Storage for MemoryStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

#[test]
fn open_files_are_reopened_next_time() {
    let mut h = Harness::new("session", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.open("a.md");
    h.open("b.md");
    let ctx = h.ctx.clone();
    h.app.request(&ctx, Action::New); // untitled tabs are not part of the session
    h.activate(1);
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut h.app, &mut storage);
    let saved: Settings = eframe::get_value(&storage, Settings::STORAGE_KEY).unwrap();
    assert_eq!(saved.open_files, [h.path("a.md"), h.path("b.md")]);
    assert_eq!(saved.active_file, 1);

    let dir = h.dir.clone();
    h.keep_dir = true;
    drop(h);
    let h = Harness::start(dir, saved, None);
    assert_eq!(h.tab_names(), ["a.md", "b.md"]);
    assert_eq!(h.app.active, 1);
}

// ---------------------------------------------------------------------------
// Version history, files from other launches
// ---------------------------------------------------------------------------

#[test]
fn saving_keeps_versions_and_an_old_one_can_be_restored() {
    let mut h = Harness::new("history", true);
    h.write("a.md", "written elsewhere");
    h.open("a.md");
    h.type_text(", then edited");
    h.wait(2.0); // auto-saved
    assert_eq!(h.read("a.md"), "written elsewhere, then edited");
    let history = h.app.disk.history.clone().unwrap();
    let versions = history.versions(&h.path("a.md"));
    let texts: Vec<String> = versions.iter().map(|v| history.read(v).unwrap()).collect();
    assert_eq!(texts, ["written elsewhere, then edited", "written elsewhere"], "plus the original");

    // Restore the original: the current text is kept, and auto-save writes the restored one.
    let original = versions.last().unwrap().clone();
    let ctx = h.ctx.clone();
    let path = h.path("a.md");
    h.app.restore_version(&ctx, &path, history.read(&original).unwrap(), "earlier");
    assert_eq!(h.app.doc.text, "written elsewhere");
    h.wait(2.0);
    assert_eq!(h.read("a.md"), "written elsewhere");
    let kinds: Vec<_> = history.versions(&path).iter().map(|v| v.kind).collect();
    assert!(kinds.contains(&crate::history::Kind::BeforeRestore), "{kinds:?}");
}

#[test]
fn the_history_window_opens_only_for_saved_files_with_versions() {
    let mut h = Harness::new("history-window", false);
    let ctx = h.ctx.clone();
    h.app.open_history(&ctx);
    assert!(h.app.history_view.is_none(), "an unsaved document has no history");
    h.write("a.md", "v1");
    h.open("a.md");
    h.app.open_history(&ctx);
    assert!(h.app.history_view.is_none(), "nothing saved yet");
    h.type_text(" v2");
    assert!(h.app.save(&ctx));
    h.app.open_history(&ctx);
    assert!(h.app.history_view.is_some());
    h.step(0.0); // draws the window: the selected version is loaded and compared
    h.activate(0); // still the same tab
    h.step(0.0);
    assert!(h.app.history_view.is_some());
}

#[test]
fn files_from_another_launch_open_in_tabs() {
    let mut h = Harness::new("open-files", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.app.tx.send(Msg::OpenFiles(vec![h.path("a.md"), h.path("b.md")])).unwrap();
    h.step(0.0);
    assert_eq!(h.tab_names(), ["a.md", "b.md"]);
    // The same file again just shows its tab.
    h.app.tx.send(Msg::OpenFiles(vec![h.path("a.md")])).unwrap();
    h.step(0.0);
    assert_eq!(h.tab_names().len(), 2);
    assert_eq!(h.app.doc.name, "a.md");
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

#[test]
fn dropped_images_go_on_a_line_of_their_own() {
    let mut h = Harness::new("images", false);
    h.write("a.md", "one two");
    h.open("a.md");
    std::fs::create_dir_all(h.path("pics")).unwrap();
    h.write("pics/x.png", "png");
    let ctx = h.ctx.clone();
    h.app.select_in_editor(&ctx, 3..3, true);
    h.app.add_images(&ctx, disk::NewImage::Files(vec![h.path("pics/x.png"), h.path("pics/x.png")]));
    assert_eq!(h.app.doc.text, "one\n![x](pics/x.png)\n![x](pics/x.png)\n two");
}

// ---------------------------------------------------------------------------
// Folder sidebar, Go to File, Find in Folder
// ---------------------------------------------------------------------------

impl Harness {
    /// Run frames until `done` (background threads: folder scans, searches, dictionaries).
    fn wait_for(&mut self, what: &str, done: impl Fn(&DotMdPadApp) -> bool) {
        for _ in 0..1000 {
            if done(&self.app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.step(0.01);
        }
        panic!("timed out waiting for {what}");
    }

    /// A folder `notes` with some documents, open in the sidebar.
    fn with_notes(name: &str) -> Self {
        let mut h = Self::new(name, false);
        for (file, text) in [
            ("notes/plan.md", "# Plan\n\nThe budget is due on Friday.\n"),
            ("notes/meetings/monday.md", "# Monday\n\nTalked about the budget.\nAnd the BUDGET again.\n"),
            ("notes/readme.txt", "nothing here\n"),
            ("notes/image.png", "not a document"),
        ] {
            let path = h.path(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let ctx = h.ctx.clone();
        h.app.open_path(&ctx, h.path("notes"));
        h.wait_for("the folder scan", |app| app.folders.folder.is_some());
        h
    }

    fn command(&mut self, command: folder::Command) {
        let ctx = self.ctx.clone();
        self.app.run_folder_command(&ctx, command);
        self.step(0.0);
    }

    fn folder_files(&self) -> Vec<String> {
        let folder = self.app.folders.folder.as_ref().unwrap();
        folder.files.iter().map(|p| folder.relative(p)).collect()
    }
}

#[test]
fn opening_a_folder_shows_its_documents() {
    let mut h = Harness::with_notes("folder-open");
    assert_eq!(h.app.settings.folder.as_deref(), Some(h.path("notes").as_path()));
    assert!(h.app.folder_visible());
    assert_eq!(h.folder_files(), ["meetings/monday.md", "plan.md", "readme.txt"]);
    h.command(folder::Command::Open(h.path("notes/plan.md")));
    assert_eq!(h.tab_names(), ["plan.md"]);
    h.app.close_folder();
    assert!(!h.app.folder_visible());
}

#[test]
fn new_rename_and_delete_from_the_sidebar() {
    let mut h = Harness::with_notes("folder-ops");
    let ctx = h.ctx.clone();
    let notes = h.path("notes");

    // New file: `.md` is added, and it opens.
    h.app.apply_naming(&ctx, folder::NamingKind::NewFile, &notes, "ideas").unwrap();
    assert!(h.path("notes/ideas.md").is_file());
    assert_eq!(h.app.doc.path.as_deref(), Some(h.path("notes/ideas.md").as_path()));
    let err = h.app.apply_naming(&ctx, folder::NamingKind::NewFile, &notes, "ideas.md").unwrap_err();
    assert!(err.contains("already exists"), "{err}");
    assert!(h.app.apply_naming(&ctx, folder::NamingKind::NewFile, &notes, "a/b").is_err());
    h.app.apply_naming(&ctx, folder::NamingKind::NewFolder, &notes, "archive").unwrap();
    assert!(h.path("notes/archive").is_dir());

    // Renaming keeps the extension, and the open tab follows the file.
    h.type_text("unsaved idea");
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("notes/ideas.md"), "thoughts").unwrap();
    assert!(h.path("notes/thoughts.md").is_file() && !h.path("notes/ideas.md").exists());
    assert_eq!(h.app.doc.name, "thoughts.md");
    assert_eq!(h.app.doc.path.as_deref(), Some(h.path("notes/thoughts.md").as_path()));
    assert!(h.app.doc.is_dirty(), "unsaved changes stay");
    h.app.save(&ctx);
    assert_eq!(std::fs::read_to_string(h.path("notes/thoughts.md")).unwrap(), "unsaved idea");

    // Renaming a folder moves the open files inside it too.
    h.open("notes/meetings/monday.md");
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("notes/meetings"), "minutes").unwrap();
    assert_eq!(h.app.doc.path.as_deref(), Some(h.path("notes/minutes/monday.md").as_path()));

    // Deleting closes the tabs without unsaved changes.
    assert_eq!(h.tab_names(), ["thoughts.md", "monday.md"]);
    h.app.delete_path(&ctx, &h.path("notes/minutes"));
    h.step(0.0);
    assert!(!h.path("notes/minutes").exists());
    assert_eq!(h.tab_names(), ["thoughts.md"]);
    // Scans run one after another; the last one shows the result of all the changes.
    let expected = ["plan.md", "readme.txt", "thoughts.md"];
    h.wait_for("the new scan", |app| app.folders.folder.as_ref().is_some_and(|f| f.files.iter().map(|p| f.relative(p)).eq(expected)));
    assert_eq!(h.folder_files(), expected);
}

#[test]
fn case_only_rename_never_replaces_a_distinct_note() {
    use std::io::Write as _;

    let mut h = Harness::new("rename-case", false);
    h.write("Note.md", "source");
    let from = h.path("Note.md");
    let to = h.path("note.md");
    let ctx = h.ctx.clone();
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&to) {
        Ok(mut other) => {
            other.write_all(b"destination").unwrap();
            drop(other);
            assert!(h.app.apply_naming(&ctx, folder::NamingKind::Rename, &from, "note.md").is_err());
            assert_eq!(h.read("Note.md"), "source");
            assert_eq!(h.read("note.md"), "destination");
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            h.app.apply_naming(&ctx, folder::NamingKind::Rename, &from, "note.md").unwrap();
            assert_eq!(h.read("note.md"), "source");
            assert!(std::fs::read_dir(&h.dir).unwrap().any(|e| e.unwrap().file_name() == "note.md"));
        }
        Err(e) => panic!("could not create rename destination: {e}"),
    }
}

#[test]
fn find_in_folder_finds_and_opens_matches() {
    let mut h = Harness::with_notes("folder-search");
    let ctx = h.ctx.clone();
    // An open file with unsaved changes is searched as it is in the editor.
    h.open("notes/plan.md");
    h.type_text("Budget cuts too.\n");
    h.app.folders.search.query = "budget".to_owned();
    h.app.start_search(&ctx);
    h.wait_for("the search", |app| app.folders.search.result.is_some());
    let (_, result) = h.app.folders.search.result.clone().unwrap();
    assert_eq!(result.total, 4, "two in each file, counting the unsaved line");
    let files: Vec<String> = result.files.iter().map(|f| file_name_of(&f.path)).collect();
    assert_eq!(files, ["monday.md", "plan.md"]);

    // Clicking a match opens the file with the match selected.
    let hit = result.files[0].hits[1].clone();
    assert_eq!(hit.text, "And the BUDGET again.");
    h.command(folder::Command::OpenHit { path: result.files[0].path.clone(), line: hit.line, start: hit.start, end: hit.end });
    assert_eq!(h.app.doc.name, "monday.md");
    let sel = h.app.selection.clone();
    let selected: String = h.app.doc.text.chars().skip(sel.start).take(sel.len()).collect();
    assert_eq!(selected, "BUDGET");
}

#[test]
fn go_to_file_offers_recent_files_first_then_the_folder() {
    let mut h = Harness::with_notes("folder-goto");
    h.write("elsewhere.md", "outside the folder");
    h.open("elsewhere.md");
    let labels: Vec<String> = h.app.go_to_candidates().into_iter().map(|(label, _)| label).collect();
    assert_eq!(labels[0], h.path("elsewhere.md").display().to_string());
    assert_eq!(&labels[1..], ["meetings/monday.md", "plan.md", "readme.txt"]);
    let candidates = h.app.go_to_candidates();
    let best = crate::workspace::best_matches("mon", &candidates, 5);
    assert_eq!(best[0].0, "meetings/monday.md");
}

#[test]
fn the_folder_is_remembered_but_forgotten_once_it_is_gone() {
    let h = Harness::with_notes("folder-session");
    let folder = h.app.settings.folder.clone();
    let mut remembered = settings(false);
    remembered.folder = folder.clone();
    let h2 = Harness::start(test_dir("folder-session-2"), remembered.clone(), None);
    assert_eq!(h2.app.settings.folder, folder);
    drop(h); // deletes the folder
    let h3 = Harness::start(test_dir("folder-session-3"), remembered, None);
    assert_eq!(h3.app.settings.folder, None);
}

// ---------------------------------------------------------------------------
// Spelling
// ---------------------------------------------------------------------------

#[test]
fn misspelled_words_are_found_and_can_be_accepted() {
    let mut h = Harness::new("spelling", false);
    h.type_text("This is a tset of the checker. `codde` and https://exampel.com are fine.\n");
    h.wait_for("the dictionaries", |app| app.spelling_mistakes_ready());
    assert_eq!(h.app.spelling_mistakes(), Some(1));

    // F7 selects it.
    let ctx = h.ctx.clone();
    h.app.selection = 0..0;
    h.app.next_spelling_mistake(&ctx);
    let sel = h.app.selection.clone();
    assert_eq!(&h.app.doc.text[sel], "tset");

    h.app.allow_word("tset");
    assert_eq!(h.app.spelling_mistakes(), Some(0));

    h.type_text("Anothr one.\n");
    assert_eq!(h.app.spelling_mistakes(), Some(1));
    h.app.settings.spell_check = false;
    assert_eq!(h.app.spelling_mistakes(), None);
}

#[test]
fn installed_dictionaries_can_be_used_and_removed() {
    let mut h = Harness::new("dictionaries", false);
    // As if downloaded: a tiny made-up language in the data folder.
    let store = crate::dictionaries::Store::new(h.path("dictionaries"));
    store.install("xx_TEST", b"SET ISO8859-1\n", b"2\nflibber\nw\xf6bble\n").unwrap();
    let dir = h.dir.clone();
    h.app.init_spelling(Some(&dir));
    assert_eq!(h.app.available_languages(), ["en_US", "da_DK", "xx_TEST"]);

    h.app.settings.spell_languages = Some(vec!["xx_TEST".to_owned()]);
    h.type_text("flibber wöbble zonk\n");
    h.wait_for("the new dictionary", |app| app.spelling_ready_for(&["xx_TEST"]));
    assert_eq!(h.app.spelling_mistakes(), Some(1), "only “zonk” is unknown");

    // Removing it also stops checking with it; with no language left nothing is marked.
    let ctx = h.ctx.clone();
    h.app.remove_dictionary(&ctx, "xx_TEST");
    assert_eq!(h.app.available_languages(), ["en_US", "da_DK"]);
    assert_eq!(h.app.settings.spell_languages, Some(vec![]));
    h.wait_for("no dictionaries", |app| app.spelling_ready_for(&[]));
    assert_eq!(h.app.spelling_mistakes(), Some(0));
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// Renders the real UI without a window and saves PNG pictures, for checking the look:
/// `DOTMDPAD_SCREENSHOTS=folder cargo test screenshots -- --ignored`.
#[test]
#[ignore]
fn screenshots() {
    let out = PathBuf::from(std::env::var("DOTMDPAD_SCREENSHOTS").expect("set DOTMDPAD_SCREENSHOTS to a folder"));
    std::fs::create_dir_all(&out).unwrap();
    let dir = test_dir("screenshots");
    std::fs::write(dir.join("notes.md"), crate::samples::WELCOME).unwrap();
    for (name, theme, mode, find, undocked) in [
        ("split-light", ThemeChoice::Light, ViewMode::Split, true, None),
        ("split-dark", ThemeChoice::Dark, ViewMode::Split, false, None),
        ("editor-light", ThemeChoice::Light, ViewMode::Editor, false, None),
        // Here the undocked window is drawn inside the main one (there is no real screen).
        ("undocked-light", ThemeChoice::Light, ViewMode::Split, false, Some(undock::Pane::Preview)),
    ] {
        let mut s = settings(false);
        s.theme = theme;
        s.view_mode = mode;
        s.spell_check = false;
        let (file, data) = (dir.join("notes.md"), dir.join(name));
        let mut harness = egui_kittest::Harness::builder()
            .with_size([1100.0, 680.0])
            // The preview's task-list checkboxes (drawn by egui_commonmark) have no accessible names.
            .with_accessibility_check(false)
            .wgpu()
            .build_eframe(|cc| DotMdPadApp::with_options(cc, vec![file], s, Some(data)));
        if find {
            harness.state_mut().find.open = true;
            harness.state_mut().find.query = "Markdown".to_owned();
        }
        if let Some(pane) = undocked {
            harness.state_mut().undock(pane);
        }
        harness.ctx.set_theme(theme.preference());
        harness.run_steps(6);
        assert!(!harness.state().settings.auto_save, "{name}: auto-save was switched on");
        let image = harness.render().expect("render");
        image.save(out.join(format!("{name}.png"))).unwrap();

        // Halfway through dragging the preview's title bar away.
        if name == "split-light" {
            let bar = harness.state().pane_headers.iter().find(|(p, _)| *p == undock::Pane::Preview).unwrap().1;
            let from = bar.left_center() + egui::vec2(40.0, 0.0);
            harness.hover_at(from);
            harness.run_steps(1);
            harness.drag_at(from);
            harness.run_steps(1);
            for i in 1..=4 {
                harness.hover_at(from + egui::vec2(-60.0, 50.0) * i as f32);
                harness.run_steps(1);
            }
            harness.render().expect("render").save(out.join("dragging-light.png")).unwrap();
        }
    }

    // Two documents side by side.
    std::fs::write(dir.join("todo.md"), "# To do\n\n- [x] Rounded corners\n- [ ] Side by side\n\nSee [the notes](notes.md).\n").unwrap();
    let mut s = settings(false);
    s.spell_check = false;
    let files = vec![dir.join("notes.md"), dir.join("todo.md")];
    let data = dir.join("pair");
    let mut harness = egui_kittest::Harness::builder()
        .with_size([1400.0, 680.0])
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(|cc| DotMdPadApp::with_options(cc, files, s, Some(data)));
    harness.ctx.set_theme(egui::ThemePreference::Light);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    harness.state_mut().run_tab_command(&ctx, tabs::TabCommand::Beside(0));
    harness.run_steps(6);
    harness.render().expect("render").save(out.join("pair-light.png")).unwrap();
    drop(harness);

    // The Links view in the sidebar, and the `[[` list.
    let notes = dir.join("folder");
    std::fs::create_dir_all(notes.join("meetings")).unwrap();
    std::fs::write(notes.join("plan.md"), "# Plan\n\nSee [Monday](meetings/monday.md) and [old](old.md).\n").unwrap();
    std::fs::write(notes.join("meetings/monday.md"), "# Monday\n\nBack to [the plan](../plan.md).\n").unwrap();
    std::fs::write(notes.join("ideas.md"), "# Ideas\n\n[Monday](meetings/monday.md)\n").unwrap();
    let mut s = settings(false);
    s.spell_check = false;
    s.view_mode = ViewMode::Editor;
    let (files, data) = (vec![notes.join("plan.md")], dir.join("links-data"));
    let mut harness = egui_kittest::Harness::builder()
        .with_size([1100.0, 520.0])
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(|cc| DotMdPadApp::with_options(cc, files, s, Some(data)));
    harness.ctx.set_theme(egui::ThemePreference::Light);
    let ctx = harness.ctx.clone();
    harness.state_mut().set_folder(&ctx, notes.clone());
    harness.state_mut().folders.view = folder::SidebarView::Links;
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        harness.run_steps(1);
    }
    harness.state_mut().open_path(&ctx, notes.join("meetings/monday.md"));
    let len = harness.state().doc.text.chars().count();
    harness.state_mut().select_in_editor(&ctx, len..len, true);
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        harness.run_steps(1);
    }
    for c in "\nSee also [[pl".chars() {
        harness.event(egui::Event::Text(c.to_string()));
        harness.run_steps(1);
    }
    harness.run_steps(3);
    harness.render().expect("render").save(out.join("links-light.png")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_preview_or_editor_can_be_undocked_and_docked_again() {
    let mut h = Harness::new("undock", false);
    h.write("a.md", "# Title\n\nSome text.\n");
    h.open("a.md");
    h.app.settings.view_mode = ViewMode::Preview;
    h.app.undock(undock::Pane::Preview);
    assert_eq!(h.app.undocked, Some(undock::Pane::Preview));
    assert_eq!(h.app.settings.view_mode, ViewMode::Split, "both are visible, in two windows");
    h.wait(0.3);
    h.type_text("More.\n");
    h.wait(0.3);
    // Choosing a view in the main window docks it again.
    let ctx = h.ctx.clone();
    h.app.dock(&ctx);
    assert_eq!(h.app.undocked, None);
    h.app.undock(undock::Pane::Editor);
    h.app.find.open = true;
    h.wait(0.3);
    h.app.dock(&ctx);
    h.step(0.0);
    assert_eq!(h.app.settings.view_mode, ViewMode::Split);
}

impl Harness {
    /// Drag the mouse from `from` to `to` (in a few steps) with the left button held.
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step_with(0.05, vec![egui::Event::PointerMoved(from)]);
        self.step_with(0.05, vec![button(from, true)]);
        for i in 1..=5 {
            let t = i as f32 / 5.0;
            self.step_with(0.05, vec![egui::Event::PointerMoved(from + (to - from) * t)]);
        }
        self.step_with(0.05, vec![button(to, false)]);
        self.step(0.05);
    }

    fn header(&self, pane: undock::Pane) -> egui::Rect {
        self.app.pane_headers.iter().find(|(p, _)| *p == pane).map(|(_, r)| *r).expect("the pane has a title bar")
    }
}

#[test]
fn dragging_a_pane_title_bar_away_undocks_it() {
    let mut h = Harness::new("undock-drag", false);
    h.type_text("# Title\n");
    h.step(0.1);
    let preview = h.header(undock::Pane::Preview);
    let start = preview.left_center() + egui::vec2(40.0, 0.0);

    // A small drag does nothing.
    h.drag(start, start + egui::vec2(30.0, 20.0));
    assert_eq!(h.app.undocked, None);

    // Dragged away: the preview gets a window of its own.
    h.drag(start, start + egui::vec2(-300.0, 200.0));
    assert_eq!(h.app.undocked, Some(undock::Pane::Preview));
    assert!(h.app.bar_drag.is_none());
    let headers: Vec<undock::Pane> = h.app.pane_headers.iter().map(|(p, _)| *p).collect();
    assert_eq!(headers, [undock::Pane::Editor], "the main window shows the editor alone");

    // Dock it again, then drag the editor out instead.
    let ctx = h.ctx.clone();
    h.app.dock(&ctx);
    h.step(0.1);
    let editor = h.header(undock::Pane::Editor);
    let start = editor.left_center() + egui::vec2(40.0, 0.0);
    h.drag(start, start + egui::vec2(500.0, 100.0));
    assert_eq!(h.app.undocked, Some(undock::Pane::Editor));
}

// ---------------------------------------------------------------------------
// Preview ↔ editor
// ---------------------------------------------------------------------------

/// A long document: 30 sections, each a heading and a paragraph of five lines.
fn long_document() -> String {
    (1..=30)
        .map(|i| format!("## Section {i}\n\nLine one of section {i}\nline two\nline three\nline four\nline five\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Harness {
    fn double_click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step_with(0.05, vec![egui::Event::PointerMoved(pos)]);
        self.step_with(0.02, vec![button(true)]);
        self.step_with(0.02, vec![button(false)]);
        self.step_with(0.02, vec![button(true)]);
        self.step_with(0.02, vec![button(false)]);
        self.step(0.05);
    }
}

#[test]
fn double_clicking_the_preview_shows_that_line_in_the_editor() {
    let mut h = Harness::new("preview-jump", false);
    h.write("long.md", &long_document());
    h.open("long.md");
    h.step(0.1);
    let placed = h.app.sync.placed.clone();
    assert_eq!(placed.len(), 60, "a heading and a paragraph per section");
    // Section 3 starts at line 16 (eight lines per section).
    let block = placed.iter().find(|p| p.first_line == 16).copied().expect("section 3");
    let rect = h.app.sync.preview_rect.unwrap();
    let offset = h.app.sync.preview.offset;
    h.double_click(egui::pos2(rect.center().x, rect.top() + block.top - offset + 3.0));
    let caret = h.app.selection.start;
    let line = h.app.doc.text.chars().take(caret).filter(|&c| c == '\n').count();
    assert_eq!(line, 16, "the cursor is at the start of the block that was double-clicked");
    assert!(h.app.selection.is_empty());
}

#[test]
fn scrolling_the_editor_brings_the_same_section_to_the_top_of_the_preview() {
    let mut h = Harness::new("preview-sync", false);
    h.write("long.md", &long_document());
    h.open("long.md");
    h.step(0.1);
    // Scroll the editor so that section 10's heading (line 72) is at the top.
    let y = h.app.editor_y_for_line(72.0).expect("editor layout");
    h.app.sync.drive_editor = Some(y);
    h.app.sync.skip_detect = false;
    for _ in 0..4 {
        h.step(0.05);
    }
    let preview_top = h.app.sync.preview.offset;
    let heading = h.app.sync.placed.iter().find(|p| p.first_line == 72).copied().unwrap();
    assert!((preview_top - heading.top).abs() < 4.0, "preview at {preview_top}, heading at {}", heading.top);
}

// ---------------------------------------------------------------------------
// Two documents at once
// ---------------------------------------------------------------------------

impl Harness {
    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step_with(0.05, vec![egui::Event::PointerMoved(pos)]);
        self.step_with(0.05, vec![button(true)]);
        self.step_with(0.05, vec![button(false)]);
        self.step(0.05);
    }

    fn pair(&self) -> Option<(String, String, bool)> {
        let name = |uid: u64| {
            let i = self.app.tabs.iter().position(|t| t.uid == uid).unwrap();
            self.app.tab_docs().nth(i).unwrap().name.clone()
        };
        self.app.pair.as_ref().map(|p| (name(p.primary), name(p.secondary), p.window))
    }

    fn active_name(&self) -> String {
        self.app.doc.name.clone()
    }
}

#[test]
fn two_documents_side_by_side() {
    let mut h = Harness::new("pair", false);
    h.write("a.md", "# Alpha\n\nfirst\n");
    h.write("b.md", "# Beta\n\nsecond\n");
    h.write("c.md", "# Gamma\n");
    h.open("a.md");
    h.open("b.md");
    // "Open to the Side" on a.md while b.md is shown: b.md left, a.md right (and active).
    let ctx = h.ctx.clone();
    h.app.run_tab_command(&ctx, tabs::TabCommand::Beside(0));
    h.step(0.1);
    assert_eq!(h.pair(), Some(("b.md".into(), "a.md".into(), false)));
    assert_eq!(h.active_name(), "a.md");

    // Drawing both, over several frames, changes neither.
    h.wait(0.5);
    assert_eq!(h.texts(), ["# Alpha\n\nfirst\n", "# Beta\n\nsecond\n"]);
    assert!(h.app.tab_docs().all(|d| !d.is_dirty()));

    // Clicking in the left document makes it the one being worked on; typing goes there.
    h.click(egui::pos2(250.0, 400.0));
    assert_eq!(h.active_name(), "b.md");
    h.type_text("more\n");
    assert_eq!(h.texts(), ["# Alpha\n\nfirst\n", "# Beta\n\nsecond\nmore\n"]);
    h.click(egui::pos2(850.0, 400.0));
    assert_eq!(h.active_name(), "a.md");

    // Another tab takes the place of the active one.
    h.open("c.md");
    h.step(0.1);
    assert_eq!(h.pair(), Some(("b.md".into(), "c.md".into(), false)));

    // Closing one of the two goes back to one document.
    h.app.request(&ctx, Action::CloseTab);
    h.step(0.1);
    assert_eq!(h.pair(), None);
}

#[test]
fn editor_link_from_inactive_pane_opens_relative_to_that_pane() {
    let mut h = Harness::new("pair-link", false);
    std::fs::create_dir(h.path("sub")).unwrap();
    h.write("sub/source.md", "[Follow](target.md)");
    h.write("sub/target.md", "linked note");
    h.write("other.md", "other note");
    h.open("sub/source.md");
    h.open("other.md");
    let ctx = h.ctx.clone();
    h.app.run_tab_command(&ctx, tabs::TabCommand::Beside(0));
    h.activate(1);
    let source = h.app.tabs[0].uid;

    h.app.with_tab(source, |app| app.queue_editor_link("target.md".into()));
    assert_eq!(h.active_name(), "other.md");
    h.step(0.1);
    assert_eq!(h.active_name(), "target.md");
    assert_eq!(h.app.doc.text, "linked note");
}

#[test]
fn dragging_a_tab_into_the_window_or_out_of_it() {
    let mut h = Harness::new("pair-drag", false);
    h.write("a.md", "alpha\n");
    h.write("b.md", "beta\n");
    h.open("a.md");
    h.open("b.md");
    h.step(0.1);
    // The tab bar is just below the toolbar; find a.md's tab by dragging from its place.
    let tab = egui::pos2(30.0, 40.0);
    h.drag(tab, egui::pos2(300.0, 400.0));
    let (left, right, window) = h.pair().expect("a pair");
    assert!(!window);
    assert_eq!(left, h.active_name(), "dropped on the left half: the dragged tab goes left");
    assert_ne!(left, right);

    let ctx = h.ctx.clone();
    h.app.close_pair(&ctx);
    h.drag(tab, egui::pos2(500.0, 900.0));
    assert!(h.pair().expect("a pair").2, "dropped outside the window: a window of its own");
    h.wait(0.3);
    h.app.close_pair(&ctx);
    assert_eq!(h.pair(), None);
}

// ---------------------------------------------------------------------------
// Links between notes
// ---------------------------------------------------------------------------

impl Harness {
    /// Type into the editor (which gets the focus), as the keyboard would.
    fn type_keys(&mut self, text: &str) {
        let ctx = self.ctx.clone();
        let end = self.app.selection.end;
        if !ctx.memory(|m| m.has_focus(self.app.editor_id)) {
            self.app.select_in_editor(&ctx, end..end, true);
            self.step(0.05);
        }
        for c in text.chars() {
            self.step_with(0.02, vec![egui::Event::Text(c.to_string())]);
        }
        self.step(0.05);
    }

    fn press(&mut self, key: egui::Key) {
        let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        self.step_with(0.02, vec![event(true)]);
        self.step_with(0.02, vec![event(false)]);
        self.step(0.05);
    }
}

#[test]
fn typing_two_brackets_links_to_another_note() {
    let mut h = Harness::with_notes("links-picker");
    h.open("notes/plan.md");
    let len = h.app.doc.text.chars().count();
    let ctx = h.ctx.clone();
    h.app.select_in_editor(&ctx, len..len, true);
    h.step(0.05);
    h.type_keys("See [[mon");
    h.press(egui::Key::Enter);
    assert!(
        h.app.doc.text.ends_with("See [Monday](meetings/monday.md)"),
        "the note's title and a relative link: {:?}",
        h.app.doc.text
    );
    assert!(h.app.link_picker.is_none());

    // Escape closes the list and leaves the text alone.
    h.type_keys(" and [[pl");
    h.press(egui::Key::Escape);
    assert!(h.app.doc.text.ends_with(" and [[pl"));
}

#[test]
fn links_view_and_following_links() {
    let mut h = Harness::with_notes("links-view");
    std::fs::write(h.path("notes/plan.md"), "# Plan\n\nSee [Monday](meetings/monday.md) and [gone](gone.md).\n").unwrap();
    h.open("notes/meetings/monday.md");
    h.app.folders.view = folder::SidebarView::Links;
    h.wait_for("the links to Monday", |app| !app.backlinks.result.is_empty());
    let found: Vec<(String, usize)> =
        h.app.backlinks.result.iter().map(|b| (file_name_of(&b.file), b.line)).collect();
    assert_eq!(found, [("plan.md".to_owned(), 2)]);

    // Following a link opens the note in a tab; a missing one says so.
    let ctx = h.ctx.clone();
    h.open("notes/plan.md");
    h.app.follow_link(&ctx, "meetings/monday.md");
    assert_eq!(h.app.doc.name, "monday.md");
    h.app.follow_link(&ctx, "../plan.md#top");
    assert_eq!(h.app.doc.name, "plan.md");
    h.app.follow_link(&ctx, "gone.md");
    assert!(h.app.toast.as_ref().is_some_and(|t| t.error && t.text.contains("gone.md")));
}

#[test]
fn links_view_refreshes_after_a_same_count_scan() {
    let mut h = Harness::with_notes("links-rescan");
    let plan = h.path("notes/plan.md");
    std::fs::write(&plan, "First link: [Monday](meetings/monday.md).\n").unwrap();
    h.open("notes/meetings/monday.md");
    h.app.folders.view = folder::SidebarView::Links;
    h.wait_for("the first backlink", |app| app.backlinks.result.iter().any(|b| b.text.starts_with("First")));

    let files = h.folder_files();
    std::fs::write(&plan, "Revised link: [Monday](meetings/monday.md).\n").unwrap();
    h.app.scan_folder(&h.ctx);
    h.wait_for("the revised backlink", |app| app.backlinks.result.iter().any(|b| b.text.starts_with("Revised")));
    assert_eq!(h.folder_files(), files);
    h.app.close_folder();
    assert!(h.app.backlinks.result.is_empty());
}

#[test]
fn renaming_a_note_updates_the_links_to_it() {
    let mut h = Harness::with_notes("links-rename");
    std::fs::write(h.path("notes/plan.md"), "# Plan\n\nSee [Monday](meetings/monday.md#notes).\n").unwrap();
    std::fs::write(h.path("notes/readme.txt"), "Start with [the plan](plan.md).\n").unwrap();
    // readme.txt is open with unsaved changes: its link is fixed in the editor.
    h.open("notes/readme.txt");
    h.type_text("More.\n");
    let end = h.app.doc.text.chars().count();
    let ctx = h.ctx.clone();
    h.app.select_in_editor(&ctx, end..end, false);
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("notes/plan.md"), "a").unwrap();
    assert_eq!(h.app.doc.text, "Start with [the plan](a.md).\nMore.\n");
    assert!(h.app.selection.end <= h.app.doc.text.chars().count());
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("notes/a.md"), "roadmap").unwrap();
    assert_eq!(h.app.doc.text, "Start with [the plan](roadmap.md).\nMore.\n");
    // Renaming a folder fixes the links into it, in a note on disk.
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("notes/meetings"), "minutes").unwrap();
    assert_eq!(h.read("notes/roadmap.md"), "# Plan\n\nSee [Monday](minutes/monday.md#notes).\n");
}

#[test]
fn unsafe_links_are_blocked_and_external_files_require_confirmation() {
    let mut h = Harness::with_notes("unsafe-links");
    std::fs::write(h.path("notes/evil.bat"), "@echo off\n").unwrap();
    std::fs::write(h.path("notes/manual.pdf"), "%PDF-1.4\n").unwrap();
    h.open("notes/plan.md");
    let ctx = h.ctx.clone();

    // Unsafe external schemes and UNC paths are rejected without opening anything.
    for dest in ["javascript:alert(1)", "ms-msdt:/id", "//attacker.example/share/a.exe", r"\\attacker.example\share\a.exe"] {
        h.app.toast = None;
        h.app.follow_link(&ctx, dest);
        assert!(h.app.toast.as_ref().is_some_and(|t| t.error), "should block {dest}");
        assert!(h.app.pending_open_file.is_none());
    }

    // Executables/scripts next to the note are blocked outright.
    h.app.toast = None;
    h.app.follow_link(&ctx, "evil.bat");
    assert!(h.app.toast.as_ref().is_some_and(|t| t.error && t.text.contains("evil.bat")));
    assert!(h.app.pending_open_file.is_none());

    // Other non-document local files ask for confirmation instead of launching directly.
    h.app.follow_link(&ctx, "manual.pdf");
    assert_eq!(h.app.pending_open_file.as_deref(), Some(h.path("notes/manual.pdf").as_path()));
    h.app.pending_open_file = None;

    // Preview OpenUrl commands: dangerous URLs and local file:// URLs are intercepted, while
    // https:// links remain allowed.
    let bat_url = format!("file:///{}", h.path("notes/evil.bat").to_string_lossy().replace('\\', "/").trim_start_matches('/'));
    ctx.output_mut(|o| {
        o.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab(&bat_url)));
        o.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("file://attacker.example/share/x.exe")));
        o.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("javascript:alert(1)")));
        o.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.com")));
    });
    h.app.open_preview_links(&ctx);
    let remaining: Vec<String> = ctx.output_mut(|o| {
        o.commands
            .drain(..)
            .filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(u) => Some(u.url),
                _ => None,
            })
            .collect()
    });
    assert_eq!(remaining, ["https://example.com"]);
}

#[test]
fn crash_recovery_with_autosave_keeps_disk_untouched_for_discard_and_does_not_resurrect_deleted_file() {
    let dir = test_dir("crash-autosave-discard");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    std::fs::write(dir.join("gone.md"), "Gone").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), Some("a.md"));
    h.type_text(" unsaved");
    h.open("gone.md");
    h.type_text(" edited");
    h.wait(3.0);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    // Delete gone.md while the app is closed.
    std::fs::remove_file(dir.join("gone.md")).unwrap();

    // Restart with auto-save ON (the default) and wait well past AUTOSAVE_DELAY.
    let mut h = Harness::start(dir, settings(true), None);
    h.wait(3.0);
    assert_eq!(h.read("a.md"), "A", "recovered tab must not overwrite disk before user edits or saves");
    assert!(!h.path("gone.md").exists(), "deleted file must not be recreated by auto-save");

    // Discard restores a.md from disk and closes the deleted tab.
    let ctx = h.ctx.clone();
    h.app.discard_recovered(&ctx);
    assert_eq!(h.tab_names(), ["a.md"]);
    assert_eq!(h.app.doc.text, "A");
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn discarding_recovery_keeps_edits_made_after_restart() {
    let dir = test_dir("discard-recovery-edits");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), None);
    h.type_text("untitled draft");
    h.open("a.md");
    h.type_text(" recovered edit");
    h.wait(3.0);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let mut h = Harness::start(dir, settings(false), None);
    h.activate(0);
    h.type_text(" and new edits");
    let ctx = h.ctx.clone();
    h.app.discard_recovered(&ctx);
    assert_eq!(h.texts(), ["untitled draft and new edits", "A"]);
    assert!(!h.app.doc.is_dirty(), "the unchanged recovered tab was reloaded");
    h.activate(0);
    assert!(h.app.doc.is_dirty());
}

#[test]
fn recovery_preserves_two_drafts_for_the_same_file_across_restarts() {
    let dir = test_dir("recovery-duplicate");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut first = Harness::start(dir.clone(), settings(false), Some("a.md"));
    let mut second = Harness::start(dir.clone(), settings(false), Some("a.md"));
    first.type_text(" first draft");
    second.type_text(" second draft");
    first.wait(3.0);
    second.wait(3.0);
    first.app.disk.crash();
    second.app.disk.crash();
    first.keep_dir = true;
    second.keep_dir = true;
    drop((first, second));

    for restart in 0..2 {
        let mut h = Harness::start(dir.clone(), settings(true), None);
        let mut texts = h.texts();
        texts.sort();
        assert_eq!(texts, ["A first draft", "A second draft"]);
        let note = h.path("a.md");
        let linked = h.app.tab_docs().find(|d| d.path.as_deref() == Some(note.as_path())).unwrap();
        let copy = h.app.tab_docs().find(|d| d.path.is_none()).unwrap();
        assert!(linked.is_dirty() && copy.is_dirty());
        assert_eq!(copy.name, "Recovered copy of a.md");
        assert_eq!(h.read("a.md"), "A");
        if restart == 0 {
            h.app.disk.crash();
            h.keep_dir = true;
        }
    }
}

#[test]
fn renaming_a_recovered_note_keeps_autosave_paused_and_updates_the_snapshot() {
    let dir = test_dir("rename-recovered-note");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), Some("a.md"));
    h.type_text(" [self](a.md)");
    h.wait(3.0);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let mut h = Harness::start(dir.clone(), settings(true), None);
    let ctx = h.ctx.clone();
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("a.md"), "b.md").unwrap();
    h.wait(3.0);
    assert_eq!(h.read("b.md"), "A");
    assert_eq!(h.app.doc.text, "A [self](b.md)");
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let mut h = Harness::start(dir, settings(true), None);
    let moved = h.path("b.md");
    assert_eq!(h.app.doc.path.as_deref(), Some(moved.as_path()));
    assert_eq!(h.app.doc.text, "A [self](b.md)");
    let ctx = h.ctx.clone();
    h.app.discard_recovered(&ctx);
    assert_eq!(h.app.doc.text, "A");
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn an_empty_detached_recovery_draft_stays_unsaved() {
    let dir = test_dir("recovery-empty-detached");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut recovery = crate::recovery::Recovery::start(dir.join("recovery")).unwrap();
    let path = dir.join("a.md");
    let identity = crate::recovery::file_identity(&std::fs::File::open(&path).unwrap()).unwrap();
    for (key, text) in [(1, "first draft"), (2, "")] {
        recovery.write(key, &crate::recovery::Snapshot {
            path: Some(path.clone()), identity: Some(identity), name: "a.md".into(), crlf: false, text: text.into(),
        }).unwrap();
    }
    recovery.crash();

    for restart in 0..2 {
        let mut h = Harness::start(dir.clone(), settings(true), None);
        let draft = h.app.tab_docs().find(|d| d.path.is_none()).unwrap();
        assert!(draft.text.is_empty() && draft.is_dirty());
        assert_eq!(draft.name, "Recovered copy of a.md");
        if restart == 0 {
            h.wait(3.0);
            h.app.disk.crash();
            h.keep_dir = true;
        } else {
            let ctx = h.ctx.clone();
            h.app.request(&ctx, Action::CloseTab);
            assert!(matches!(h.app.pending, Some(Pending { action: Action::CloseTab, .. })));
        }
    }
}

#[test]
fn interrupted_rename_does_not_attach_recovery_to_a_replacement_file() {
    let dir = test_dir("recovery-interrupted-move");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), Some("a.md"));
    h.type_text(" unsaved draft");
    let moved = h.app.paths_for_move(&h.path("a.md"), &h.path("b.md"));
    h.app.prepare_recovery_for_move(&moved).unwrap();
    std::fs::rename(h.path("a.md"), h.path("b.md")).unwrap();
    h.write("a.md", "Replacement");
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let h = Harness::start(dir, settings(true), Some("a.md"));
    let draft = h.app.tab_docs().find(|d| d.path.is_none()).unwrap();
    assert_eq!(draft.text, "A unsaved draft");
    assert!(draft.is_dirty());
    assert_eq!(h.read("a.md"), "Replacement");
    assert_eq!(h.read("b.md"), "A");
}

#[test]
fn a_relative_open_follows_an_absolute_sidebar_rename() {
    let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let from = dir.path().join("a.md");
    let to = dir.path().join("b.md");
    std::fs::write(&from, "A").unwrap();
    let relative = from.strip_prefix(std::env::current_dir().unwrap()).unwrap();
    let mut h = Harness::new("rename-relative-open", false);
    let ctx = h.ctx.clone();
    h.app.open_path(&ctx, relative.to_path_buf());
    h.type_text(" unsaved");

    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &from, "b.md").unwrap();
    assert_eq!(h.app.doc.path.as_deref(), Some(to.as_path()));
    assert_eq!(h.app.doc.text, "A unsaved");
    assert_eq!(std::fs::read_to_string(to).unwrap(), "A");
}

#[cfg(windows)]
#[test]
fn windows_rename_tracks_a_tab_opened_with_different_path_casing() {
    let mut h = Harness::new("rename-case-alias", false);
    std::fs::create_dir(h.path("Notes")).unwrap();
    h.write("Notes/Plan.md", "A");
    let alias = h.path("NOTES/PLAN.md");
    if !alias.exists() {
        return; // This volume is case-sensitive.
    }
    let ctx = h.ctx.clone();
    h.app.open_path(&ctx, alias);
    h.type_text(" unsaved");
    h.app.apply_naming(&ctx, folder::NamingKind::Rename, &h.path("Notes"), "Archive").unwrap();
    let path = h.app.doc.path.as_ref().unwrap();
    assert_eq!(path.parent(), Some(h.path("Archive").as_path()));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "A");
    assert_eq!(h.app.doc.text, "A unsaved");
    let copies = std::fs::read_dir(h.path("recovery")).unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect::<Vec<_>>();
    assert!(copies.iter().any(|snapshot| snapshot.contains(&format!("path: {}", path.display()))));
}

#[test]
fn recovery_does_not_attach_to_a_replacement_after_another_window_renames() {
    let dir = test_dir("recovery-cross-window-rename");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut editor = Harness::start(dir.clone(), settings(false), Some("a.md"));
    let mut other = Harness::start(dir.clone(), settings(false), None);
    let ctx = other.ctx.clone();
    other.app.apply_naming(&ctx, folder::NamingKind::Rename, &other.path("a.md"), "b.md").unwrap();
    other.write("a.md", "A");
    editor.type_text(" unsaved");
    editor.wait(3.0);
    editor.app.disk.crash();
    editor.keep_dir = true;
    other.keep_dir = true;
    drop((editor, other));

    let mut h = Harness::start(dir, settings(true), Some("a.md"));
    let index = h.app.tab_docs().position(|doc| doc.path.is_none()).unwrap();
    h.activate(index);
    assert_eq!(h.app.doc.text, "A unsaved");
    h.type_text(" after restart");
    h.wait(3.0);
    assert_eq!(h.read("a.md"), "A");
    assert_eq!(h.read("b.md"), "A");
}

#[test]
fn discarding_recovery_clears_the_snapshot_before_the_next_frame() {
    let dir = test_dir("discard-recovery-crash");
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let mut h = Harness::start(dir.clone(), settings(false), Some("a.md"));
    h.type_text(" unsaved draft");
    h.wait(3.0);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let mut h = Harness::start(dir.clone(), settings(false), None);
    let ctx = h.ctx.clone();
    h.app.discard_recovered(&ctx);
    h.app.disk.crash();
    h.keep_dir = true;
    drop(h);

    let h = Harness::start(dir, settings(false), Some("a.md"));
    assert_eq!(h.texts(), ["A"]);
    assert!(!h.app.doc.is_dirty());
}

#[test]
fn modal_isolates_shortcuts_and_preserves_target_tab_and_quit_discarded() {
    let mut h = Harness::new("modal-isolation", false);
    h.write("a.md", "A");
    h.write("b.md", "B");
    h.write("c.md", "C");
    h.open("a.md");
    h.type_text("!");
    h.open("b.md");
    h.type_text("?");
    let ctx = h.ctx.clone();

    // Start quitting: discard a.md, so the modal now asks about b.md.
    h.app.perform(&ctx, Action::Quit);
    assert_eq!(h.app.doc.name, "a.md");
    h.app.answer_unsaved(&ctx, UnsavedChoice::DontSave);
    assert_eq!(h.app.doc.name, "b.md");
    assert!(matches!(h.app.pending, Some(Pending { action: Action::Quit, .. })));

    // Pressing Ctrl+Tab or Ctrl+W while the modal is open must be ignored.
    h.step_with(
        0.05,
        vec![
            egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        ],
    );
    assert_eq!(h.app.doc.name, "b.md");
    assert!(matches!(h.app.pending, Some(Pending { action: Action::Quit, .. })));

    // External Msg::OpenFiles while modal is open is deferred until the modal closes.
    h.app.tx.send(Msg::OpenFiles(vec![h.path("c.md")])).unwrap();
    h.step(0.05);
    assert_eq!(h.tab_names(), ["a.md", "b.md"], "deferred while modal is open");

    // Even if close_tabs supersedes Quit, quit_discarded must be cleared so a later Quit still asks about a.md.
    let b_uid = h.app.tabs[1].uid;
    h.app.close_tabs(&ctx, vec![b_uid], None);
    assert!(h.app.quit_discarded.is_empty());
    // Suppose active tab somehow switched to a.md while prompt belongs to b.md: DontSave must close b.md, not a.md.
    h.activate(0);
    assert_eq!(h.app.doc.name, "a.md");
    h.app.answer_unsaved(&ctx, UnsavedChoice::DontSave);
    assert_eq!(h.tab_names(), ["a.md"], "b.md was closed and a.md preserved");

    // Once modal is closed, deferred c.md opens on the next step.
    h.step(0.05);
    assert_eq!(h.tab_names(), ["a.md", "c.md"]);
    // And quitting still asks about dirty a.md (quit_discarded was cleared).
    h.app.perform(&ctx, Action::Quit);
    assert_eq!(h.app.doc.name, "a.md");
    assert!(matches!(h.app.pending, Some(Pending { action: Action::Quit, .. })));
}

#[test]
fn ticking_tab_indented_task_checkbox_in_preview_does_not_panic() {
    let mut h = Harness::new("preview-checkbox", false);
    h.app.settings.view_mode = ViewMode::Preview;
    h.app.doc.text = "-\t\t[ ] tab task\n\nSee [ref][r].\n\n[r]: https://example.com\n".to_owned();
    h.app.doc.mark_changed();
    h.step(0.05);

    // Find the first checkbox in preview (near the top-left of the preview block) and verify
    // clicking across the preview line toggles without panicking or splicing `[r]: ...`.
    let preview_rect = h.app.sync.preview_rect.expect("preview rendered");
    let first = h.app.sync.placed.first().expect("task list block placed");
    let y = preview_rect.top() + (first.top + first.bottom) * 0.5;
    for dx in [20.0, 28.0, 36.0, 44.0, 52.0] {
        if h.app.doc.text.contains("[x]") {
            break;
        }
        let pos = egui::pos2(preview_rect.left() + dx, y);
        h.click(pos);
    }
    assert!(h.app.doc.text.contains("[x] tab task"), "checkbox toggled: {:?}", h.app.doc.text);
    assert_eq!(h.app.doc.text.matches("[r]: https://example.com").count(), 1, "defs not spliced into block");
}

#[test]
fn find_replace_replaces_unfocused_match_and_editing_across_emoji_does_not_panic() {
    let mut h = Harness::new("find-replace-emoji", false);
    h.type_text("foo bar a😀foo");
    let ctx = h.ctx.clone();
    h.app.open_find(&ctx, true);
    h.app.find.query = "foo".to_owned();
    h.app.find.replacement = "baz".to_owned();
    h.app.goto_match(&ctx, true);
    // Render a frame while the find bar holds focus so TextEdit collapses its unfocused cursor.
    h.step(0.05);
    assert_eq!(h.app.find.current, Some(0));

    h.app.replace_current(&ctx);
    h.step(0.05);
    assert_eq!(h.app.doc.text, "baz bar a😀foo");

    // Inserting before an emoji and an open Find match via TextEdit must not panic on stale byte offsets.
    h.app.select_in_editor(&ctx, 0..0, true);
    h.step(0.05);
    h.step_with(0.05, vec![egui::Event::Text("x".to_owned())]);
    assert_eq!(h.app.doc.text, "xbaz bar a😀foo");
}

#[test]
fn deleting_a_clean_open_file_writes_a_recovery_snapshot() {
    let mut h = Harness::new("deleted-clean-recovery", true);
    h.write("a.md", "keep me");
    h.open("a.md");
    std::fs::remove_file(h.path("a.md")).unwrap();
    h.wait(1.2);
    assert!(h.app.doc.is_dirty());
    let rec_dir = h.dir.join("recovery");
    let snapshots: Vec<_> = std::fs::read_dir(&rec_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("txt"))
        .collect();
    assert!(!snapshots.is_empty(), "expected recovery snapshot in {rec_dir:?}");
}

#[test]
fn dirty_title_uses_unicode_bullet_and_virtualized_preview_keeps_all_blocks() {
    let mut h = Harness::new("title-bullet-preview", false);
    h.app.settings.view_mode = ViewMode::Preview;
    let body = (0..40).map(|i| format!("## Section {i}\n\nParagraph {i} with enough text to fill height.\n")).collect::<Vec<_>>().join("\n");
    h.type_text(&body);
    assert!(h.app.last_title.starts_with('\u{25CF}'), "unexpected dirty title: {:?}", h.app.last_title);

    // Second frame enters virtualized path (`can_virtualize == true`); all blocks must stay placed.
    let count_first = h.app.sync.placed.len();
    assert!(count_first >= 40);
    h.step(0.05);
    assert_eq!(h.app.sync.placed.len(), count_first);
}
