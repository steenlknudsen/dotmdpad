//! The "Version history" window: earlier versions of the open file, what changed since each
//! one, and restoring one.

use std::path::PathBuf;
use std::time::SystemTime;

use egui::{Align, Color32, Id, Layout, RichText, ScrollArea, TextStyle, vec2};
use similar::{ChangeTag, TextDiff};

use super::{DotMdPadApp, dialog_frame};
use crate::history::{Kind, Version, describe_time};

/// Unchanged lines shown around each change; longer unchanged stretches are folded.
const CONTEXT: usize = 3;

pub struct HistoryView {
    /// The tab (and file) the history belongs to.
    uid: u64,
    path: PathBuf,
    versions: Vec<Version>,
    selected: usize,
    show_changes: bool,
    /// The selected version's text: (index, text or error).
    loaded: Option<(usize, Result<String, String>)>,
    /// Diff lines for (selected, document revision).
    diff: Option<((usize, u64), Vec<DiffLine>)>,
}

enum DiffLine {
    Same(String),
    /// In the version, not in the document now.
    Removed(String),
    /// In the document now, not in the version.
    Added(String),
    /// Unchanged lines left out.
    Folded(usize),
}

/// Compare a version (`old`) with the document now (`new`), folding long unchanged stretches.
fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    let diff = TextDiff::from_lines(old, new);
    let all: Vec<(ChangeTag, String)> = diff
        .iter_all_changes()
        .map(|c| (c.tag(), c.to_string_lossy().trim_end_matches(['\n', '\r']).to_owned()))
        .collect();
    let changed: Vec<bool> = all.iter().map(|(tag, _)| *tag != ChangeTag::Equal).collect();
    let near_change = |i: usize| {
        let from = i.saturating_sub(CONTEXT);
        let to = (i + CONTEXT + 1).min(changed.len());
        changed[from..to].iter().any(|&c| c)
    };
    let mut out = Vec::new();
    let mut folded = 0;
    for (i, (tag, line)) in all.into_iter().enumerate() {
        match tag {
            ChangeTag::Equal if !near_change(i) => {
                folded += 1;
                continue;
            }
            _ if folded > 0 => {
                out.push(DiffLine::Folded(folded));
                folded = 0;
            }
            _ => {}
        }
        out.push(match tag {
            ChangeTag::Equal => DiffLine::Same(line),
            ChangeTag::Delete => DiffLine::Removed(line),
            ChangeTag::Insert => DiffLine::Added(line),
        });
    }
    if folded > 0 {
        out.push(DiffLine::Folded(folded));
    }
    out
}

impl DotMdPadApp {
    /// Show the version history of the active document.
    pub(super) fn open_history(&mut self, ctx: &egui::Context) {
        let Some(path) = self.doc.path.clone() else {
            self.notify(ctx, "Versions are kept for saved files. Save this document first.");
            return;
        };
        let Some(history) = &self.disk.history else {
            self.notify_error(ctx, "Version history is not available.");
            return;
        };
        let versions = history.versions(&path);
        if versions.is_empty() {
            let name = self.doc.name.clone();
            self.notify(ctx, format!("No earlier versions of {name} yet: a version is kept each time it is saved."));
            return;
        }
        self.history_view = Some(HistoryView {
            uid: self.active_uid(),
            path,
            versions,
            selected: 0,
            show_changes: true,
            loaded: None,
            diff: None,
        });
    }

    pub(super) fn history_ui(&mut self, ctx: &egui::Context) {
        let active = self.active_uid();
        let Some(view) = &mut self.history_view else { return };
        if view.uid != active || self.doc.path.as_deref() != Some(view.path.as_path()) {
            self.history_view = None; // another tab or file is showing
            return;
        }
        let Some(history) = self.disk.history.clone() else { return };
        if view.loaded.as_ref().is_none_or(|(i, _)| *i != view.selected) {
            let text = history.read(&view.versions[view.selected]).map_err(|e| e.to_string());
            view.loaded = Some((view.selected, text.map(|t| t.replace("\r\n", "\n"))));
        }
        let key = (view.selected, self.doc.revision);
        if view.show_changes && view.diff.as_ref().is_none_or(|(k, _)| *k != key) {
            let lines = match &view.loaded {
                Some((_, Ok(text))) => diff_lines(text, &self.doc.text),
                _ => Vec::new(),
            };
            view.diff = Some((key, lines));
        }

        let now = SystemTime::now();
        let screen = ctx.content_rect().size();
        let (mut close, mut restore) = (false, false);
        let name = self.doc.name.clone();
        let modal = egui::Modal::new(Id::unique("version-history")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            let width = (screen.x - 80.0).clamp(360.0, 1400.0);
            let height = (screen.y - 160.0).max(220.0);
            ui.set_width(width);
            let weak = ui.visuals().weak_text_color();
            ui.horizontal(|ui| {
                ui.heading("Version history");
                ui.label(RichText::new(&name).color(weak));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    let can_restore = matches!(view.loaded, Some((_, Ok(_))));
                    if ui
                        .add_enabled(can_restore, egui::Button::new(RichText::new("Restore This Version").strong()))
                        .on_hover_text("Replace the document's text with this version. The current text is kept in the history.")
                        .clicked()
                    {
                        restore = true;
                    }
                    ui.separator();
                    ui.selectable_value(&mut view.show_changes, false, "Full text");
                    ui.selectable_value(&mut view.show_changes, true, "Changes since");
                });
            });
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                // The list of versions.
                ui.vertical(|ui| {
                    ui.set_width(220.0);
                    ScrollArea::vertical().id_salt("versions").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                        for (i, version) in view.versions.iter().enumerate() {
                            let mut text = RichText::new(describe_time(version.time, now));
                            if i == 0 {
                                text = text.strong();
                            }
                            let label = version.kind.label();
                            let button = egui::Button::selectable(view.selected == i, text)
                                .shortcut_text(RichText::new(label).small().color(weak))
                                .min_size(vec2(210.0, 0.0));
                            let hover = match version.kind {
                                Kind::Saved => "Saved in dotMDpad",
                                Kind::Original => "The file as it was before dotMDpad first saved it",
                                Kind::Outside => "Changed by another program",
                                Kind::BeforeRestore => "The text just before an older version was restored",
                            };
                            if ui.add(button).on_hover_text(hover).clicked() {
                                view.selected = i;
                            }
                        }
                    });
                });
                ui.separator();
                // The selected version.
                ui.vertical(|ui| {
                    let mono = TextStyle::Monospace.resolve(ui.style());
                    match &view.loaded {
                        Some((_, Err(e))) => {
                            ui.label(RichText::new(format!("Could not read this version: {e}")).color(ui.visuals().error_fg_color));
                        }
                        Some((_, Ok(text))) if !view.show_changes => {
                            ScrollArea::both().id_salt("version-text").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                                ui.label(RichText::new(text).font(mono.clone()));
                            });
                        }
                        Some((_, Ok(_))) => {
                            let lines = view.diff.as_ref().map(|(_, l)| l.as_slice()).unwrap_or_default();
                            let (added, removed) = lines.iter().fold((0, 0), |(a, r), l| match l {
                                DiffLine::Added(_) => (a + 1, r),
                                DiffLine::Removed(_) => (a, r + 1),
                                _ => (a, r),
                            });
                            let summary = if added + removed == 0 {
                                "Same as the document now.".to_owned()
                            } else {
                                format!("Since this version: {added} line(s) added, {removed} removed.")
                            };
                            ui.label(RichText::new(summary).color(weak));
                            let dark = ui.visuals().dark_mode;
                            let (add_bg, del_bg) = if dark {
                                (Color32::from_rgb(28, 60, 36), Color32::from_rgb(74, 30, 34))
                            } else {
                                (Color32::from_rgb(218, 246, 224), Color32::from_rgb(253, 222, 224))
                            };
                            ScrollArea::both().id_salt("version-diff").max_height(height - 24.0).auto_shrink([false, false]).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for line in lines {
                                    let (prefix, text, bg) = match line {
                                        DiffLine::Same(t) => ("  ", t.as_str(), None),
                                        DiffLine::Removed(t) => ("− ", t.as_str(), Some(del_bg)),
                                        DiffLine::Added(t) => ("+ ", t.as_str(), Some(add_bg)),
                                        DiffLine::Folded(n) => {
                                            ui.label(RichText::new(format!("   … {n} unchanged line{} …", if *n == 1 { "" } else { "s" })).font(mono.clone()).color(weak));
                                            continue;
                                        }
                                    };
                                    let mut rich = RichText::new(format!("{prefix}{text}")).font(mono.clone());
                                    if let Some(bg) = bg {
                                        rich = rich.background_color(bg);
                                    }
                                    ui.label(rich);
                                }
                            });
                        }
                        None => {
                            ui.spinner();
                        }
                    }
                });
            });
        });
        if modal.should_close() {
            close = true;
        }
        if restore {
            let text = match &self.history_view.as_ref().and_then(|v| v.loaded.clone()) {
                Some((_, Ok(text))) => text.clone(),
                _ => return,
            };
            let view = self.history_view.take().expect("open");
            let when = describe_time(view.versions[view.selected].time, now);
            self.restore_version(ctx, &view.path, text, &when);
        } else if close {
            self.history_view = None;
        }
    }

    /// Replace the document's text with an older version (keeping the current text as a version).
    pub(super) fn restore_version(&mut self, ctx: &egui::Context, path: &std::path::Path, text: String, when: &str) {
        if let Some(history) = &self.disk.history
            && let Err(e) = history.record_before_restore(path, &self.doc.text, SystemTime::now())
        {
            self.notify_error(ctx, format!("Could not keep the current text in history before restoring: {e}"));
            return;
        }
        let len = text.chars().count();
        let sel = self.selection.start.min(len)..self.selection.end.min(len);
        self.doc.text = text;
        self.doc.mark_changed();
        self.md_cache = egui_commonmark::CommonMarkCache::default();
        self.select_in_editor(ctx, sel, true);
        self.notify(ctx, format!("Restored the version from {when}. The text before it is in the history too."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(lines: &[DiffLine]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                DiffLine::Same(t) => format!(" {t}"),
                DiffLine::Removed(t) => format!("-{t}"),
                DiffLine::Added(t) => format!("+{t}"),
                DiffLine::Folded(n) => format!("…{n}"),
            })
            .collect()
    }

    #[test]
    fn diff_shows_changes_with_context_and_folds_the_rest() {
        let old: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 10\n", "line ten\n");
        assert_eq!(
            render(&diff_lines(&old, &new)),
            ["…6", " line 7", " line 8", " line 9", "-line 10", "+line ten", " line 11", " line 12", " line 13", "…7"]
        );
        assert!(diff_lines("same\n", "same\n").iter().all(|l| matches!(l, DiffLine::Folded(_))));
    }
}
