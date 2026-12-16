//! Spell check in the editor (desktop): wavy underlines under misspelled words, suggestions on
//! right-click, and "next mistake" (F7).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{Receiver, channel};

use egui::text::CCursor;
use egui::{Color32, Id, Pos2, RichText, Stroke, Ui, pos2};

use super::DotMdPadApp;
use crate::dictionaries::{self, Download, Store};
use crate::spell::{self, SpellCheck, Speller};

const SUGGESTIONS: usize = 7;

/// Cached spelling marks for the inactive second pane: `((uid, revision, generation), ranges)`.
pub(super) type OtherTabMarks = ((u64, u64, u64), Vec<Range<usize>>);

#[derive(Default)]
pub(super) struct Spelling {
    check: Option<SpellCheck>,
    /// The languages of the dictionaries loaded (or being loaded).
    requested: Option<Vec<String>>,
    loading: Option<Receiver<(Vec<String>, Speller)>>,
    /// English plus the system's language (worked out once).
    default_languages: Option<Vec<String>>,
    /// Words ignored until dotMDpad closes.
    ignored: Vec<String>,
    /// Bumped whenever the dictionaries or allowed words change.
    generation: u64,
    /// (tab, revision, generation) that `ranges` were worked out for.
    pub(super) key: Option<(u64, u64, u64)>,
    /// Misspelled words in the active document (character ranges).
    ranges: Vec<Range<usize>>,
    /// Second-pane cache so split-document `pair` mode doesn't re-check both documents every frame.
    pub(super) other: Option<OtherTabMarks>,
    /// The misspelled word that was right-clicked: (uid, revision, range, word).
    pub(super) menu: Option<(u64, u64, Range<usize>, String)>,
    suggestions: HashMap<String, Vec<String>>,
    suggesting: Option<(String, Receiver<Vec<String>>)>,
    pub show_words: bool,
    /// Downloaded and installed dictionaries.
    store: Option<Store>,
    /// Their codes (kept up to date by this module).
    installed: Vec<String>,
    /// Dictionaries being downloaded.
    downloads: HashMap<String, Receiver<Result<(), String>>>,
    /// Why a download failed, by code.
    download_errors: HashMap<String, String>,
    pub show_languages: bool,
    /// Typed in the Languages window to filter the list.
    filter: String,
}

impl DotMdPadApp {
    /// Where downloaded dictionaries are kept (`None`: nowhere, they can't be added).
    pub(super) fn init_spelling(&mut self, data_dir: Option<&std::path::Path>) {
        self.spelling.store = data_dir.map(|d| Store::new(d.join("dictionaries")));
        self.refresh_installed();
    }

    fn refresh_installed(&mut self) {
        self.spelling.installed = self.spelling.store.as_ref().map(Store::installed).unwrap_or_default();
        self.spelling.default_languages = None;
    }

    fn spell_languages(&mut self) -> Vec<String> {
        if let Some(langs) = &self.settings.spell_languages {
            return langs.clone();
        }
        let installed = &self.spelling.installed;
        self.spelling.default_languages.get_or_insert_with(|| spell::default_languages(installed)).clone()
    }

    /// Languages that can be checked: built in, then downloaded or installed (by name).
    pub(super) fn available_languages(&self) -> Vec<String> {
        let mut codes: Vec<String> = spell::LANGUAGES.iter().map(|l| l.code.to_owned()).collect();
        codes.extend(self.spelling.installed.iter().filter(|c| !codes.contains(c)).cloned().collect::<Vec<_>>());
        codes
    }

    /// Check spelling in `code` too (or not).
    fn set_language(&mut self, code: &str, on: bool) {
        let mut langs = self.spell_languages();
        langs.retain(|c| c != code);
        if on {
            langs.push(code.to_owned());
        }
        self.settings.spell_languages = Some(langs);
        self.settings.spell_check = true;
    }

    fn start_download(&mut self, ctx: &egui::Context, entry: &'static Download) {
        let Some(store) = self.spelling.store.clone() else { return };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(store.download(entry));
            ctx.request_repaint();
        });
        self.spelling.download_errors.remove(entry.code);
        self.spelling.downloads.insert(entry.code.to_owned(), rx);
    }

    /// Finished downloads: use the new language right away.
    fn finish_downloads(&mut self, ctx: &egui::Context) {
        let done: Vec<(String, Result<(), String>)> = self
            .spelling
            .downloads
            .iter()
            .filter_map(|(code, rx)| rx.try_recv().ok().map(|r| (code.clone(), r)))
            .collect();
        for (code, result) in done {
            self.spelling.downloads.remove(&code);
            match result {
                Ok(()) => {
                    self.refresh_installed();
                    self.set_language(&code, true);
                    self.notify(ctx, format!("{} spell checking is ready", dictionaries::name_of(&code)));
                }
                Err(e) => {
                    self.notify_error(ctx, format!("{}: {e}", dictionaries::name_of(&code)));
                    self.spelling.download_errors.insert(code, e);
                }
            }
        }
    }

    /// Install dictionaries from a file the user picks.
    fn install_dictionary_file(&mut self, ctx: &egui::Context) {
        let Some(store) = self.spelling.store.clone() else { return };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Install a Spelling Dictionary")
            .add_filter("Dictionaries (.oxt, .dic, .aff)", &["oxt", "dic", "aff"])
            .add_filter("All files", &["*"])
            .pick_file()
        else {
            return;
        };
        match store.install_file(&path) {
            Ok(codes) => {
                self.refresh_installed();
                for code in &codes {
                    self.set_language(code, true);
                }
                let names: Vec<String> = codes.iter().map(|c| dictionaries::name_of(c)).collect();
                self.notify(ctx, format!("Installed: {}", names.join(", ")));
            }
            Err(e) => self.notify_error(ctx, e),
        }
    }

    pub(super) fn remove_dictionary(&mut self, ctx: &egui::Context, code: &str) {
        let Some(store) = &self.spelling.store else { return };
        match store.remove(code) {
            Ok(()) => {
                if let Some(langs) = &mut self.settings.spell_languages {
                    langs.retain(|c| c != code);
                }
                self.refresh_installed();
                self.spelling.requested = None; // reload without it
            }
            Err(e) => self.notify_error(ctx, format!("Could not remove the dictionary: {e}")),
        }
    }

    /// Load dictionaries when needed (on a background thread) and pick up suggestions.
    pub(super) fn spelling_tick(&mut self, ctx: &egui::Context) {
        self.finish_downloads(ctx);
        if !self.settings.spell_check {
            return;
        }
        let wanted = self.spell_languages();
        if let Some(rx) = &self.spelling.loading
            && let Ok((langs, speller)) = rx.try_recv()
        {
            self.spelling.loading = None;
            if langs == wanted {
                let allowed = self.settings.personal_words.iter().chain(&self.spelling.ignored).cloned();
                self.spelling.check = Some(SpellCheck::new(speller, allowed.collect::<Vec<_>>()));
                self.spelling.generation += 1;
                self.spelling.suggestions.clear();
            }
        }
        if self.spelling.loading.is_none() && self.spelling.requested.as_ref() != Some(&wanted) {
            let (tx, rx) = channel();
            let (langs, ctx, store) = (wanted.clone(), ctx.clone(), self.spelling.store.clone());
            std::thread::spawn(move || {
                let speller = Speller::load(&langs, store.as_ref());
                let _ = tx.send((langs, speller));
                ctx.request_repaint();
            });
            self.spelling.loading = Some(rx);
            self.spelling.requested = Some(wanted);
        }
        if let Some((word, rx)) = &self.spelling.suggesting
            && let Ok(list) = rx.try_recv()
        {
            self.spelling.suggestions.insert(word.clone(), list);
            self.spelling.suggesting = None;
        }
    }

    /// Work out the misspelled words of the active document (if it changed).
    pub(super) fn refresh_spelling(&mut self) {
        let Some(check) = self.spelling.check.as_mut().filter(|_| self.settings.spell_check) else {
            self.spelling.ranges.clear();
            self.spelling.key = None;
            return;
        };
        let key = (self.tabs[self.active].uid, self.doc.revision, self.spelling.generation);
        if self.spelling.key == Some(key) {
            return;
        }
        if self.spelling.other.as_ref().is_some_and(|(k, _)| *k == key)
            && let Some((other_key, other_ranges)) = self.spelling.other.take()
        {
            if let Some(prev_key) = self.spelling.key.replace(other_key) {
                self.spelling.other = Some((prev_key, std::mem::take(&mut self.spelling.ranges)));
            }
            self.spelling.ranges = other_ranges;
            return;
        }
        if let Some(prev_key) = self.spelling.key.take() {
            self.spelling.other = Some((prev_key, std::mem::take(&mut self.spelling.ranges)));
        }
        let bytes = check.misspelled(&self.doc.text);
        // Byte ranges to character ranges, in one pass.
        let mut chars = Vec::with_capacity(bytes.len());
        let (mut byte, mut char_idx) = (0usize, 0usize);
        let mut iter = self.doc.text.chars();
        let mut to_char = |target: usize| {
            while byte < target {
                match iter.next() {
                    Some(c) => {
                        byte += c.len_utf8();
                        char_idx += 1;
                    }
                    None => break,
                }
            }
            char_idx
        };
        for r in bytes {
            let start = to_char(r.start);
            let end = to_char(r.end);
            chars.push(start..end);
        }
        self.spelling.ranges = chars;
        self.spelling.key = Some(key);
    }

    /// Number of misspelled words in the active document (once the dictionaries are loaded).
    pub(super) fn spelling_mistakes(&mut self) -> Option<usize> {
        self.refresh_spelling();
        (self.settings.spell_check && self.spelling.check.is_some()).then_some(self.spelling.ranges.len())
    }

    /// Select the next misspelled word after the cursor (wrapping around).
    pub(super) fn next_spelling_mistake(&mut self, ctx: &egui::Context) {
        if !self.settings.spell_check {
            self.settings.spell_check = true;
            self.notify(ctx, "Spell check is on");
            return;
        }
        self.refresh_spelling();
        let caret = self.current_selection(ctx).end;
        let next = self.spelling.ranges.iter().find(|r| r.start >= caret).or(self.spelling.ranges.first()).cloned();
        match next {
            Some(range) => {
                if !self.settings.view_mode.shows_editor() {
                    self.settings.view_mode = crate::settings::ViewMode::Split;
                }
                self.select_in_editor(ctx, range, true);
            }
            None if self.spelling.check.is_none() => self.notify(ctx, "The dictionaries are still loading"),
            None => self.notify(ctx, "No spelling mistakes found"),
        }
    }

    /// Underline the misspelled words in the visible part of the editor, and offer
    /// suggestions when one is right-clicked.
    pub(super) fn spelling_in_editor(&mut self, ui: &Ui, out: &egui::text_edit::TextEditOutput, clip: egui::Rect) {
        self.refresh_spelling();
        let uid = self.tabs[self.active].uid;
        if self.spelling.ranges.is_empty() {
            if self.spelling.menu.as_ref().is_some_and(|m| m.0 == uid) {
                self.spelling.menu = None;
            }
            return;
        }
        let galley = &out.galley;
        let origin = out.galley_pos;
        // The word being typed isn't marked until the cursor leaves it.
        let focused = out.response.has_focus();
        let caret = out.cursor_range.map(|c| c.primary.index.0);
        let first = galley.cursor_from_pos(clip.min - origin).index.0;
        let last = galley.cursor_from_pos(pos2(clip.max.x, clip.max.y) - origin).index.0;
        let from = self.spelling.ranges.partition_point(|r| r.end < first);
        let color = if ui.visuals().dark_mode { Color32::from_rgb(0xF0, 0x60, 0x60) } else { Color32::from_rgb(0xD0, 0x20, 0x20) };
        let painter = ui.painter().with_clip_rect(clip);
        for r in self.spelling.ranges[from..].iter().take_while(|r| r.start <= last) {
            if focused && caret == Some(r.end) {
                continue;
            }
            let a = galley.pos_from_cursor(CCursor::new(r.start)).translate(origin.to_vec2());
            let b = galley.pos_from_cursor(CCursor::new(r.end)).translate(origin.to_vec2());
            if (a.min.y - b.min.y).abs() > 1.0 {
                continue; // wrapped in the middle of the word
            }
            wavy_line(&painter, a.min.x, b.min.x, a.max.y - 1.0, color);
        }

        // Right-click on a misspelled word: suggestions.
        if out.response.secondary_clicked()
            && let Some(pos) = out.response.interact_pointer_pos()
        {
            let at = galley.cursor_from_pos(pos - origin).index.0;
            let rev = self.doc.revision;
            self.spelling.menu = self.spelling.ranges.iter().find(|r| r.start <= at && at <= r.end).map(|r| {
                let start = crate::editing::char_to_byte(&self.doc.text, r.start);
                let end = crate::editing::char_to_byte(&self.doc.text, r.end);
                (uid, rev, r.clone(), self.doc.text[start..end].to_owned())
            });
            if let Some((_, _, _, word)) = &self.spelling.menu {
                self.start_suggestions(ui.ctx(), word.clone());
            }
        }
    }

    fn start_suggestions(&mut self, ctx: &egui::Context, word: String) {
        let Some(check) = &self.spelling.check else { return };
        if self.spelling.suggestions.contains_key(&word) {
            return;
        }
        let (tx, rx) = channel();
        let (speller, ctx, w) = (check.speller().clone(), ctx.clone(), word.clone());
        std::thread::spawn(move || {
            let _ = tx.send(speller.suggest(&w, SUGGESTIONS));
            ctx.request_repaint();
        });
        self.spelling.suggesting = Some((word, rx));
    }

    /// The right-click menu for a misspelled word (call with the editor's response).
    pub(super) fn spelling_menu(&mut self, ctx: &egui::Context, response: &egui::Response) {
        // Only in the editor of the document it was opened in (two can be on screen).
        let Some((uid, revision, range, word)) = self.spelling.menu.clone() else { return };
        if uid != self.tabs[self.active].uid {
            return;
        }
        let current_slice = {
            let start = crate::editing::char_to_byte(&self.doc.text, range.start);
            let end = crate::editing::char_to_byte(&self.doc.text, range.end);
            self.doc.text.get(start..end)
        };
        if revision != self.doc.revision || current_slice != Some(word.as_str()) {
            self.spelling.menu = None;
            return;
        }
        let mut chosen: Option<String> = None;
        let mut allow: Option<bool> = None; // Some(true): add to the dictionary; Some(false): ignore
        let shown = response.context_menu(|ui| {
            match self.spelling.suggestions.get(&word) {
                Some(list) if list.is_empty() => {
                    ui.label(RichText::new("No suggestions").weak());
                }
                Some(list) => {
                    for s in list {
                        if ui.button(RichText::new(s).strong()).clicked() {
                            ui.close();
                            chosen = Some(s.clone());
                        }
                    }
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Looking for suggestions…").weak());
                    });
                }
            }
            ui.separator();
            if ui.button(format!("Add “{word}” to Dictionary")).clicked() {
                ui.close();
                allow = Some(true);
            }
            if ui.button("Ignore").on_hover_text("Accept this word until dotMDpad closes").clicked() {
                ui.close();
                allow = Some(false);
            }
        });
        if shown.is_none() {
            self.spelling.menu = None;
        }
        if let Some(replacement) = chosen {
            crate::find::replace_range(&mut self.doc.text, range.clone(), &replacement);
            self.doc.mark_changed();
            let end = range.start + replacement.chars().count();
            self.select_in_editor(ctx, end..end, true);
            self.spelling.menu = None;
        }
        if let Some(add) = allow {
            if add {
                if !self.settings.personal_words.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
                    self.settings.personal_words.push(word.clone());
                    self.settings.personal_words.sort_by_key(|w| w.to_lowercase());
                }
            } else {
                self.spelling.ignored.push(word.clone());
            }
            self.allow_word(&word);
            self.spelling.menu = None;
        }
    }

    pub(super) fn allow_word(&mut self, word: &str) {
        if let Some(check) = &mut self.spelling.check {
            check.allow(word);
        }
        self.spelling.generation += 1;
    }

    /// Edit → Spelling.
    pub(super) fn spelling_submenu(&mut self, ui: &mut Ui, next_shortcut: &str) {
        ui.checkbox(&mut self.settings.spell_check, "Check Spelling")
            .on_hover_text("Underline misspelled words in the editor. Right-click one for suggestions.");
        if ui.add(egui::Button::new("Next Mistake").shortcut_text(next_shortcut)).clicked() {
            self.next_spelling_mistake(ui.ctx());
        }
        ui.separator();
        ui.label(RichText::new("Languages").weak());
        let langs = self.spell_languages();
        for code in self.available_languages() {
            let mut on = langs.contains(&code);
            if ui.checkbox(&mut on, dictionaries::name_of(&code)).changed() {
                self.set_language(&code, on);
            }
        }
        if self.spelling.store.is_some()
            && ui.button("More Languages…").on_hover_text("Download dictionaries for other languages").clicked()
        {
            self.spelling.show_languages = true;
        }
        ui.separator();
        if ui.button("Personal Dictionary…").clicked() {
            self.spelling.show_words = true;
        }
    }

    /// The words added to the dictionary, with a way to remove them.
    pub(super) fn personal_dictionary_ui(&mut self, ctx: &egui::Context) {
        let mut show = self.spelling.show_words;
        let mut remove = None;
        egui::Window::new("Personal Dictionary")
            .id(Id::unique("personal-dictionary"))
            .open(&mut show)
            .default_size([300.0, 360.0])
            .collapsible(false)
            .show(ctx, |ui| {
                if self.settings.personal_words.is_empty() {
                    ui.label(RichText::new("No words yet. Right-click a word marked as misspelled and choose “Add to Dictionary”.").weak());
                }
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (i, word) in self.settings.personal_words.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("🗙").on_hover_text("Remove").clicked() {
                                remove = Some(i);
                            }
                            ui.label(word);
                        });
                    }
                });
            });
        self.spelling.show_words = show;
        if let Some(i) = remove {
            self.settings.personal_words.remove(i);
            // Reload so the word is checked again.
            self.spelling.requested = None;
        }
    }
}

/// A red zigzag under a word.
fn wavy_line(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    if x1 - x0 < 2.0 {
        return;
    }
    let step = 2.0;
    let mut points: Vec<Pos2> = Vec::new();
    let mut x = x0;
    let mut up = false;
    while x < x1 {
        points.push(pos2(x, if up { y - 1.5 } else { y }));
        x += step;
        up = !up;
    }
    points.push(pos2(x1, if up { y - 1.5 } else { y }));
    painter.add(egui::Shape::line(points, Stroke::new(1.0, color)));
}

#[cfg(test)]
impl DotMdPadApp {
    /// The dictionaries are loaded.
    pub(super) fn spelling_mistakes_ready(&self) -> bool {
        self.spelling.check.is_some()
    }

    /// The dictionaries for `langs` are loaded.
    pub(super) fn spelling_ready_for(&self, langs: &[&str]) -> bool {
        self.spelling.loading.is_none()
            && self.spelling.check.is_some()
            && self.spelling.requested.as_ref().is_some_and(|r| r.iter().map(String::as_str).eq(langs.iter().copied()))
    }
}

impl DotMdPadApp {
    /// The "Spelling Languages" window: choose languages, download more, install from a file.
    pub(super) fn languages_ui(&mut self, ctx: &egui::Context) {
        if !self.spelling.show_languages {
            return;
        }
        let mut show = true;
        let mut toggle: Option<(String, bool)> = None;
        let mut remove: Option<String> = None;
        let mut download: Option<&'static Download> = None;
        let mut from_file = false;
        let langs = self.spell_languages();
        let builtin: Vec<&str> = spell::LANGUAGES.iter().map(|l| l.code).collect();

        egui::Window::new("Spelling Languages")
            .id(Id::unique("spelling-languages"))
            .open(&mut show)
            .default_size([420.0, 520.0])
            .collapsible(false)
            .show(ctx, |ui| {
                let weak = ui.visuals().weak_text_color();
                ui.label(RichText::new("CHECK SPELLING IN").small().strong().color(weak));
                for code in self.available_languages() {
                    ui.horizontal(|ui| {
                        let mut on = langs.contains(&code);
                        if ui.checkbox(&mut on, dictionaries::name_of(&code)).changed() {
                            toggle = Some((code.clone(), on));
                        }
                        if builtin.contains(&code.as_str()) {
                            ui.label(RichText::new("built in").small().color(weak));
                        } else if ui.small_button("Remove").clicked() {
                            remove = Some(code.clone());
                        }
                    });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("GET MORE LANGUAGES").small().strong().color(weak));
                ui.add(egui::TextEdit::singleline(&mut self.spelling.filter).hint_text("Find a language").desired_width(f32::INFINITY));

                // Your system's language first, then alphabetically.
                let suggested: Vec<&str> =
                    sys_locale::get_locale().map(|l| dictionaries::for_locale(&l).iter().map(|d| d.code).collect()).unwrap_or_default();
                let filter = self.spelling.filter.to_lowercase();
                let mut entries: Vec<&'static Download> = dictionaries::CATALOG
                    .iter()
                    .filter(|d| !builtin.contains(&d.code) && !self.spelling.installed.iter().any(|c| c == d.code))
                    .filter(|d| filter.is_empty() || d.name.to_lowercase().contains(&filter) || d.code.to_lowercase().contains(&filter))
                    .collect();
                entries.sort_by_key(|d| suggested.iter().position(|s| *s == d.code).unwrap_or(usize::MAX));

                egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                    if entries.is_empty() {
                        ui.label(RichText::new("No more languages match.").color(weak));
                    }
                    for entry in entries {
                        ui.horizontal(|ui| {
                            ui.label(entry.name);
                            ui.label(RichText::new(format!("{:.1} MB", f64::from(entry.size_kb) / 1024.0)).small().color(weak));
                            ui.hyperlink_to(RichText::new("ℹ").small(), entry.page())
                                .on_hover_text("Details and licence (on github.com)");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if self.spelling.downloads.contains_key(entry.code) {
                                    ui.spinner();
                                    ui.label(RichText::new("Downloading…").small().color(weak));
                                } else {
                                    let label = if self.spelling.download_errors.contains_key(entry.code) { "Try Again" } else { "Download" };
                                    if ui.small_button(label).clicked() {
                                        download = Some(entry);
                                    }
                                    if let Some(e) = self.spelling.download_errors.get(entry.code) {
                                        ui.label(RichText::new("failed").small().color(ui.visuals().error_fg_color)).on_hover_text(e);
                                    }
                                }
                            });
                        });
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Dictionaries come from LibreOffice's collection on GitHub; each has its own open-source licence.",
                    )
                    .small()
                    .color(weak),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Install from File…").clicked() {
                        from_file = true;
                    }
                    ui.label(RichText::new("A LibreOffice dictionary (.oxt), or Hunspell .dic and .aff files").small().color(weak));
                });
            });

        self.spelling.show_languages = show;
        if let Some((code, on)) = toggle {
            self.set_language(&code, on);
        }
        if let Some(code) = remove {
            self.remove_dictionary(ctx, &code);
        }
        if let Some(entry) = download {
            self.start_download(ctx, entry);
        }
        if from_file {
            self.install_dictionary_file(ctx);
        }
    }
}
