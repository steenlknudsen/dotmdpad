//! Undocking: the editor or the preview in a window of its own (for example on a second
//! screen), while the main window shows the other one.
//!
//! Each pane has a small title bar: drag it away (or out of the window) to undock the pane
//! where you let go, or click its 🗗 button. In the undocked window, drag its top bar back
//! over the main window, click *Dock*, or close the window to dock it again.

use egui::{Align2, CursorIcon, FontId, Pos2, Rect, RichText, Sense, Ui, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2};

use super::{DotMdPadApp, ScrollMetrics};
use crate::settings::ViewMode;

/// Dragging a pane's title bar this far (in points) undocks it.
const UNDOCK_DISTANCE: f32 = 90.0;

/// The editor or the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Editor,
    Preview,
}

impl Pane {
    pub fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Preview => "Preview",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Editor => Self::Preview,
            Self::Preview => Self::Editor,
        }
    }
}

/// A title bar being dragged: a pane's (to undock it) or the undocked window's (to dock it).
#[derive(Debug, Clone)]
pub(super) struct BarDrag {
    pane: Pane,
    from: Pos2,
    /// The last pointer position seen in the window.
    last: Pos2,
    /// The pointer went outside the window.
    left: bool,
}

impl BarDrag {
    fn far_enough(&self) -> bool {
        self.left || self.last.distance(self.from) > UNDOCK_DISTANCE
    }

    /// Follow the pointer while the button is held.
    fn update(&mut self, ctx: &egui::Context) {
        match ctx.input(|i| i.pointer.latest_pos()) {
            Some(pos) if ctx.content_rect().contains(pos) => self.last = pos,
            Some(pos) => {
                self.last = pos;
                self.left = true;
            }
            None => self.left = true,
        }
    }
}

/// The undocked window.
pub(super) fn window_id() -> ViewportId {
    ViewportId::from_hash_of("dotmdpad-undocked")
}

/// Where on the screen a point of the current window is (`None` if the window's position
/// isn't known).
pub(super) fn on_screen(ctx: &egui::Context, pos: Pos2) -> Option<Pos2> {
    ctx.input(|i| i.viewport().inner_rect).map(|r| r.min + pos.to_vec2())
}

impl DotMdPadApp {
    /// Put `pane` in a window of its own.
    pub(super) fn undock(&mut self, pane: Pane) {
        self.undocked = Some(pane);
        // Both are visible (in different windows), so editing commands work as in Split view.
        self.settings.view_mode = ViewMode::Split;
    }

    /// Bring the undocked pane back into the main window, side by side.
    pub(super) fn dock(&mut self, ctx: &egui::Context) {
        if self.undocked.take().is_some() {
            self.settings.view_mode = ViewMode::Split;
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
    }

    /// A pane's title bar: its name and the 🗗 button. Drag it away to undock the pane.
    pub(super) fn pane_header(&mut self, ui: &mut Ui, pane: Pane) {
        let ctx = ui.ctx().clone();
        let height = if self.settings.compact_ui { 18.0 } else { 22.0 };
        let (rect, drag) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::drag());
        self.pane_headers.push((pane, rect));
        let weak = ui.visuals().weak_text_color();
        if self.pair.is_some() {
            // Two documents: say which one this is, and which one is being worked on.
            let (color, font) = if self.showing_other {
                (weak, FontId::proportional(12.0))
            } else {
                (ui.visuals().hyperlink_color, FontId::proportional(12.5))
            };
            let text = format!("{}  ·  {}", self.doc.name, pane.label().to_lowercase());
            ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, text, font, color);
            return;
        }
        ui.painter().text(
            rect.left_center() + vec2(10.0, 0.0),
            Align2::LEFT_CENTER,
            pane.label().to_uppercase(),
            FontId::proportional(11.0),
            weak,
        );
        let button = Rect::from_min_size(pos2(rect.right() - 30.0, rect.top()), vec2(26.0, height));
        let tip = format!("Open the {} in a window of its own (or drag this bar away)", pane.label().to_lowercase());
        if ui.put(button, egui::Button::new(RichText::new("🗗").color(weak)).frame(false)).on_hover_text(tip).clicked() {
            self.undock(pane);
        }

        if drag.hovered() && !drag.dragged() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        if drag.drag_started() {
            let from = drag.interact_pointer_pos().unwrap_or(rect.center());
            self.bar_drag = Some(BarDrag { pane, from, last: from, left: false });
        }
        let Some(state) = self.bar_drag.as_mut().filter(|d| d.pane == pane && self.undocked.is_none()) else { return };
        if drag.dragged() {
            state.update(&ctx);
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            let hint = if state.far_enough() { "Release to open it in a new window" } else { "Drag away to undock" };
            drag_ghost(&ctx, state.last, pane.label(), hint, state.far_enough());
        }
        if drag.drag_stopped() {
            let state = self.bar_drag.take().expect("checked above");
            if state.far_enough() {
                // The new window opens where the pane was dropped.
                self.undock_position = on_screen(&ctx, state.last - vec2(60.0, 16.0));
                self.undock(pane);
            }
        }
    }

    /// The main window's content while a pane is undocked: the other pane, full size. Shows
    /// the undocked window too, and keeps the two scrolled in step.
    pub(super) fn undocked_content(&mut self, ui: &mut Ui, pane: Pane) {
        let ctx = ui.ctx().clone();
        let here = self.pane_ui(ui, pane.other(), egui::Margin::same(self.pane_gap()), true);
        let Some(there) = self.undocked_window(&ctx, pane) else { return };
        let (editor, preview) = if pane == Pane::Preview { (here, there) } else { (there, here) };
        self.sync_scroll(&ctx, editor, preview);
    }

    /// Show `pane` in its own window. Returns its scroll position, or `None` if the window was
    /// closed (and the pane docked again).
    fn undocked_window(&mut self, ctx: &egui::Context, pane: Pane) -> Option<ScrollMetrics> {
        let title = format!("{} — {} — dotMDpad", self.doc.name, pane.label());
        let mut builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([760.0, 820.0])
            .with_min_inner_size([320.0, 240.0]);
        // Only when it opens: afterwards the window stays where the user puts it.
        if let Some(pos) = self.undock_position.take() {
            builder = builder.with_position(pos);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            builder = builder.with_icon(crate::icon::icon_data());
        }
        let mut closed = false;
        let metrics = ctx.show_viewport_immediate(window_id(), builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            if ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
            }
            // Keyboard shortcuts typed in this window.
            self.handle_child_shortcuts(&ctx);
            let backdrop = egui::Frame::new().fill(ctx.global_style().visuals.panel_fill);
            egui::Panel::top("undocked-bar")
                .frame(egui::Frame::side_top_panel(&ctx.global_style()).inner_margin(egui::Margin::symmetric(8, 3)))
                .show(ui, |ui| {
                    if self.undocked_bar(ui, pane) {
                        closed = true;
                    }
                });
            let metrics = egui::CentralPanel::default()
                .frame(backdrop)
                .show(ui, |ui| {
                    if pane == Pane::Editor && self.find.open {
                        self.find_bar(ui);
                    }
                    self.pane_ui(ui, pane, egui::Margin::same(self.pane_gap()), false)
                })
                .inner;
            #[cfg(not(target_arch = "wasm32"))]
            self.open_preview_links(&ctx);
            #[cfg(target_arch = "wasm32")]
            super::filter_web_preview_links(&ctx);
            metrics
        });
        if closed {
            self.dock(ctx);
            return None;
        }
        Some(metrics)
    }

    /// The undocked window's top bar: the document's name and *Dock*. Drag it over the main
    /// window to dock. Returns `true` to dock.
    fn undocked_bar(&mut self, ui: &mut Ui, pane: Pane) -> bool {
        let ctx = ui.ctx().clone();
        let height = ui.spacing().interact_size.y + 2.0;
        let (rect, drag) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::drag());
        let dragging = self.bar_drag.as_ref().is_some_and(|d| d.pane == pane) && drag.dragged();
        let over_main = self.bar_drag.as_ref().is_some_and(|d| over_main_window(&ctx, d.last));
        let (text, color) = if dragging && over_main {
            ("Release to dock it in the main window".to_owned(), ui.visuals().hyperlink_color)
        } else if dragging {
            ("Drag over the main window to dock".to_owned(), ui.visuals().weak_text_color())
        } else {
            (self.doc.name.clone(), ui.visuals().strong_text_color())
        };
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, egui::TextStyle::Body.resolve(ui.style()), color);
        let button = Rect::from_min_size(pos2(rect.right() - 56.0, rect.top()), vec2(56.0, height));
        let tip = format!("Put the {} back in the main window (or drag this bar onto it)", pane.label().to_lowercase());
        let mut dock = ui.put(button, egui::Button::new("Dock")).on_hover_text(tip).clicked();

        if drag.hovered() && !drag.dragged() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        if drag.drag_started() {
            let from = drag.interact_pointer_pos().unwrap_or(rect.center());
            self.bar_drag = Some(BarDrag { pane, from, last: from, left: false });
        }
        if let Some(state) = self.bar_drag.as_mut().filter(|d| d.pane == pane) {
            if drag.dragged() {
                state.update(&ctx);
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            if drag.drag_stopped() {
                dock |= over_main_window(&ctx, state.last);
                self.bar_drag = None;
            }
        }
        dock
    }
}

/// Is `pos` (in the undocked window) over the main window?
fn over_main_window(ctx: &egui::Context, pos: Pos2) -> bool {
    let main = ctx.input(|i| i.raw.viewports.get(&ViewportId::ROOT).and_then(|v| v.inner_rect));
    match (main, on_screen(ctx, pos)) {
        (Some(main), Some(screen)) => main.contains(screen),
        _ => false,
    }
}

/// A preview of the pane following the pointer while its title bar is dragged.
fn drag_ghost(ctx: &egui::Context, at: Pos2, title: &str, hint: &str, ready: bool) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("pane-drag-ghost")));
    let visuals = ctx.global_style().visuals.clone();
    let rect = Rect::from_min_size(at - vec2(60.0, 14.0), vec2(260.0, 150.0));
    let accent = visuals.selection.bg_fill;
    let fill = visuals.panel_fill.gamma_multiply(0.92);
    painter.rect(
        rect,
        super::PANE_RADIUS,
        fill,
        egui::Stroke::new(if ready { 2.0 } else { 1.0 }, if ready { accent } else { visuals.weak_text_color() }),
        egui::StrokeKind::Inside,
    );
    painter.text(rect.left_top() + vec2(14.0, 12.0), Align2::LEFT_TOP, title, FontId::proportional(15.0), visuals.strong_text_color());
    painter.text(rect.left_top() + vec2(14.0, 36.0), Align2::LEFT_TOP, hint, FontId::proportional(12.0), visuals.weak_text_color());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_far_enough_undocks() {
        let mut d = BarDrag { pane: Pane::Preview, from: pos2(100.0, 100.0), last: pos2(100.0, 100.0), left: false };
        assert!(!d.far_enough());
        d.last = pos2(150.0, 130.0);
        assert!(!d.far_enough(), "a small drag doesn't count");
        d.last = pos2(250.0, 100.0);
        assert!(d.far_enough());
        d.last = pos2(110.0, 100.0);
        d.left = true;
        assert!(d.far_enough(), "out of the window always counts");
    }
}
