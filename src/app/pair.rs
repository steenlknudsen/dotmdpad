//! Two documents at once: side by side in the main window, or the second one in a window of
//! its own. Open one with the tab menu (*Open to the Side*, *Open in New Window*) or by
//! dragging a tab down into the window (left or right half) or out of it.
//!
//! The document being worked on is always the active tab (`self.doc`); the other one is
//! drawn by swapping it in for a moment, so it gets the full editor and preview. Clicking in
//! it makes it the active one.

use egui::{Align2, FontId, Id, Pos2, Rect, Ui, ViewportBuilder, ViewportCommand, ViewportId, vec2};

use super::DotMdPadApp;
use super::undock;

/// The two documents shown, by tab uid.
#[derive(Debug, Clone)]
pub(super) struct Pair {
    /// Left (or in the main window).
    pub primary: u64,
    /// Right (or in its own window).
    pub secondary: u64,
    pub window: bool,
    /// The active tab last frame: when another tab becomes active, it takes that one's place.
    last_active: u64,
}

/// Where a tab dragged out of the tab bar would go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Drop {
    Left,
    Right,
    Window,
}

/// A tab being dragged (uid, the active tab when the drag started, last pointer position,
/// the pointer left the window).
#[derive(Debug, Clone)]
pub(super) struct TabDrag {
    pub uid: u64,
    pub previous: u64,
    pub last: Pos2,
    pub left: bool,
}

fn window_id() -> ViewportId {
    ViewportId::from_hash_of("dotmdpad-second-document")
}

/// Where a tab dropped at `pos` goes: nowhere while still near the tab bar (that's
/// reordering), otherwise the half of the window it is over, or a window of its own.
pub(super) fn drop_target(content: Rect, tab_bar_bottom: f32, pos: Pos2, left_window: bool) -> Option<Drop> {
    if left_window || !content.contains(pos) {
        return Some(Drop::Window);
    }
    if pos.y < tab_bar_bottom + 40.0 {
        return None;
    }
    Some(if pos.x < content.center().x { Drop::Left } else { Drop::Right })
}

impl DotMdPadApp {
    fn uid_index(&self, uid: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.uid == uid)
    }

    /// Show tab `index` next to the current document (`Drop::Right`/`Left`) or in a window of
    /// its own. If it *is* the current document, the one shown before it goes on the other side.
    pub(super) fn open_beside(&mut self, ctx: &egui::Context, index: usize, place: Drop, previous: Option<u64>) {
        let Some(uid) = self.tabs.get(index).map(|t| t.uid) else { return };
        let active = self.active_uid();
        let other = if uid != active {
            Some(active)
        } else {
            // The tab shown before this one, or a neighbour.
            previous
                .filter(|&p| p != uid && self.uid_index(p).is_some())
                .or_else(|| index.checked_sub(1).map(|i| self.tabs[i].uid))
                .or_else(|| self.tabs.get(index + 1).map(|t| t.uid))
        };
        let Some(other) = other else {
            self.notify(ctx, "Open another document first, to show two side by side");
            return;
        };
        self.dock(ctx);
        let (primary, secondary) = if place == Drop::Left { (uid, other) } else { (other, uid) };
        self.pair = Some(Pair { primary, secondary, window: place == Drop::Window, last_active: active });
        if let Some(i) = self.uid_index(uid) {
            self.activate(ctx, i);
        }
    }

    /// Back to one document.
    pub(super) fn close_pair(&mut self, ctx: &egui::Context) {
        if self.pair.take().is_some_and(|p| p.window) {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
    }

    /// Keep the pair in step with the tabs: a newly activated tab takes the place of the one
    /// that was active; a closed tab ends the pair.
    pub(super) fn fix_pair(&mut self) {
        let active = self.active_uid();
        let Some((a, b)) = self.pair.as_ref().map(|p| (p.primary, p.secondary)) else { return };
        if a == b || self.uid_index(a).is_none() || self.uid_index(b).is_none() {
            self.pair = None;
            return;
        }
        let Some(pair) = &mut self.pair else { return };
        if active != a && active != b {
            if pair.last_active == a {
                pair.primary = active;
            } else {
                pair.secondary = active;
            }
        }
        pair.last_active = active;
    }

    /// Run `f` with tab `uid` as the current document (swapping it in if it isn't).
    pub(super) fn with_tab<R>(&mut self, uid: u64, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let index = self.uid_index(uid)?;
        if index == self.active {
            return Some(f(self));
        }
        let previous_uid = self.active_uid();
        self.park();
        self.active = index;
        self.unpark();
        self.showing_other = true;
        let result = f(self);
        self.showing_other = false;
        if let Some(previous) = self.uid_index(previous_uid) {
            self.park();
            self.active = previous;
            self.unpark();
        }
        Some(result)
    }

    /// Draw document `uid` (editor and/or preview, as the view is set). Clicking in it makes
    /// it the document being worked on.
    fn doc_view(&mut self, ui: &mut Ui, uid: u64) {
        let rect = ui.max_rect();
        let active = uid == self.active_uid();
        self.with_tab(uid, |app| {
            if active && app.find.open {
                app.find_bar(ui);
            }
            app.content(ui);
        });
        let clicked = ui.input(|i| (i.pointer.primary_pressed() || i.pointer.secondary_pressed()) && i.pointer.interact_pos().is_some_and(|p| rect.contains(p)));
        if clicked && !active
            && let Some(index) = self.uid_index(uid)
        {
            let ctx = ui.ctx().clone();
            self.activate(&ctx, index);
        }
    }

    /// The main window's content with two documents.
    pub(super) fn pair_content(&mut self, ui: &mut Ui) {
        let Some(pair) = self.pair.clone() else { return };
        if pair.window {
            self.doc_view(ui, pair.primary);
            let ctx = ui.ctx().clone();
            self.second_window(&ctx, pair.secondary);
            return;
        }
        let available = ui.available_width();
        egui::Panel::left(Id::unique("pair-left"))
            .resizable(true)
            .default_size(available / 2.0)
            .size_range(260.0..=(available - 260.0).max(280.0))
            .frame(egui::Frame::new())
            .show(ui, |ui| self.doc_view(ui, pair.primary));
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.doc_view(ui, pair.secondary));
    }

    /// The second document in a window of its own. Closing it goes back to one document.
    fn second_window(&mut self, ctx: &egui::Context, uid: u64) {
        let Some(name) = self.with_tab(uid, |app| app.doc.name.clone()) else { return };
        let mut builder = ViewportBuilder::default()
            .with_title(format!("{name} — dotMDpad"))
            .with_inner_size([900.0, 820.0])
            .with_min_inner_size([360.0, 240.0]);
        if let Some(pos) = self.undock_position.take() {
            builder = builder.with_position(pos);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            builder = builder.with_icon(crate::icon::icon_data());
        }
        let mut closed = false;
        ctx.show_viewport_immediate(window_id(), builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            if ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
            }
            if !self.has_modal_open()
                && ctx.input(|i| i.viewport().focused.unwrap_or(false))
                && let Some(idx) = self.uid_index(uid)
            {
                self.activate(&ctx, idx);
            }
            self.handle_child_shortcuts(&ctx);
            let backdrop = egui::Frame::new().fill(ctx.global_style().visuals.panel_fill);
            egui::CentralPanel::default().frame(backdrop).show(ui, |ui| self.doc_view(ui, uid));
            #[cfg(not(target_arch = "wasm32"))]
            self.open_preview_links(&ctx);
            #[cfg(target_arch = "wasm32")]
            super::filter_web_preview_links(&ctx);
        });
        if closed {
            self.close_pair(ctx);
        }
    }

    /// Tab dragging: remember it, and show where it would go when dropped outside the tab bar.
    pub(super) fn tab_drag_update(&mut self, ctx: &egui::Context, uid: u64, previous: u64, tab_bar_bottom: f32) {
        let drag = self.tab_drag.get_or_insert(TabDrag { uid, previous, last: Pos2::ZERO, left: false });
        match ctx.input(|i| i.pointer.latest_pos()) {
            Some(pos) if ctx.content_rect().contains(pos) => {
                drag.last = pos;
                drag.left = false;
            }
            Some(pos) => {
                drag.last = pos;
                drag.left = true;
            }
            None => drag.left = true,
        }
        let content = Rect::from_min_max(egui::pos2(ctx.content_rect().left(), tab_bar_bottom), ctx.content_rect().max);
        let Some(target) = drop_target(ctx.content_rect(), tab_bar_bottom, drag.last, drag.left) else { return };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("tab-drop-hint")));
        let visuals = ctx.global_style().visuals.clone();
        let accent = visuals.selection.bg_fill;
        let (area, text) = match target {
            Drop::Left => (Rect::from_min_max(content.min, egui::pos2(content.center().x, content.max.y)), "Show on the left"),
            Drop::Right => (Rect::from_min_max(egui::pos2(content.center().x, content.min.y), content.max), "Show on the right"),
            Drop::Window => (content, "Release to open in a new window"),
        };
        let area = area.shrink(8.0);
        painter.rect(area, super::PANE_RADIUS, accent.gamma_multiply(0.25), egui::Stroke::new(2.0, accent), egui::StrokeKind::Inside);
        painter.text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(18.0), visuals.strong_text_color());
    }

    /// A tab was let go: open it beside the current document if it was dropped in the window
    /// (or out of it).
    pub(super) fn tab_drag_end(&mut self, ctx: &egui::Context, tab_bar_bottom: f32) {
        let Some(drag) = self.tab_drag.take() else { return };
        let Some(target) = drop_target(ctx.content_rect(), tab_bar_bottom, drag.last, drag.left) else { return };
        let Some(index) = self.uid_index(drag.uid) else { return };
        if target == Drop::Window {
            self.undock_position = undock::on_screen(ctx, drag.last - vec2(80.0, 20.0));
        }
        self.open_beside(ctx, index, target, Some(drag.previous));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_targets() {
        let content = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 700.0));
        assert_eq!(drop_target(content, 60.0, egui::pos2(300.0, 70.0), false), None, "still at the tab bar");
        assert_eq!(drop_target(content, 60.0, egui::pos2(300.0, 300.0), false), Some(Drop::Left));
        assert_eq!(drop_target(content, 60.0, egui::pos2(700.0, 300.0), false), Some(Drop::Right));
        assert_eq!(drop_target(content, 60.0, egui::pos2(700.0, 900.0), false), Some(Drop::Window));
        assert_eq!(drop_target(content, 60.0, egui::pos2(700.0, 300.0), true), Some(Drop::Window));
    }
}
