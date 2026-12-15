//! Print preview (Windows): the pages exactly as they will print on the default printer's
//! paper, rendered by the same pipeline as printing.

use std::sync::atomic::Ordering;

use egui::{Align, Color32, Id, Layout, Rect, RichText, ScrollArea, Sense, Vec2, pos2, vec2};

use super::{DotMdPadApp, dialog_frame};
use crate::export::{self, PageOptions};
use crate::platform::{self, Msg, PreviewMsg};

const ZOOM_STEP: f32 = 1.25;

pub struct PrintPreview {
    id: u64,
    /// Pixels per point the pages are rendered at.
    scale: f32,
    pages: Vec<Option<egui::TextureHandle>>,
    count: Option<u32>,
    paper: String,
    printer: String,
    /// Page size in points (100 % zoom = real size).
    page_size: Option<Vec2>,
    /// `None` = show whole pages.
    zoom: Option<f32>,
    fit: f32,
    error: Option<String>,
}

impl DotMdPadApp {
    pub(super) fn open_print_preview(&mut self, ctx: &egui::Context) {
        let Some(browser) = crate::pdf::find_browser() else {
            self.notify_error(
                ctx,
                "Print preview needs Microsoft Edge or Google Chrome to lay out the pages. \
                 Use File → Print via browser instead.",
            );
            return;
        };
        let id = self.preview_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let scale = ctx.pixels_per_point();
        self.preview = Some(PrintPreview {
            id,
            scale,
            pages: Vec::new(),
            count: None,
            paper: String::new(),
            printer: String::new(),
            page_size: None,
            zoom: None,
            fit: 1.0,
            error: None,
        });

        let text = self.doc.text.clone();
        let title = self.doc.stem().to_owned();
        let base = platform::base_url_for(self.doc.path.as_deref());
        let (w_cm, h_cm) = self.settings.paper.size_cm();
        let fallback_paper = (w_cm * 10.0, h_cm * 10.0);
        let (tx, generation, repaint) = (self.tx.clone(), self.preview_gen.clone(), ctx.clone());
        std::thread::spawn(move || {
            let send = |msg: PreviewMsg| {
                let _ = tx.send(Msg::Preview(msg));
                repaint.request_repaint();
            };
            let result = (|| -> Result<(), String> {
                // Lay out for the paper of the default printer, which the print dialog starts with.
                let (paper_mm, printer) = match crate::winprint::default_printer() {
                    Some(job) => {
                        let printer = job.open()?;
                        (printer.paper_mm(), printer.name().to_owned())
                    }
                    None => (fallback_paper, "no printer set up".to_owned()),
                };
                let size = format!("{:.1}mm {:.1}mm", paper_mm.0, paper_mm.1);
                let html = export::standalone_html(
                    &text,
                    &PageOptions { title: &title, base_url: base.as_deref(), auto_print_nonce: None, page_size: Some(&size) },
                );
                let pdf = std::env::temp_dir().join(format!("dotmdpad-preview-{}.pdf", platform::nonce()));
                let laid_out = crate::pdf::html_to_pdf(&browser, &html, &pdf);
                let paper = crate::winprint::paper_label(paper_mm);
                let rendered = laid_out.and_then(|()| {
                    crate::winprint::render_pdf_pages(&pdf, scale, |index, pages, img| {
                        if generation.load(Ordering::SeqCst) != id {
                            return false; // the preview was closed
                        }
                        if index == 0 {
                            send(PreviewMsg::Layout { id, pages, paper: paper.clone(), printer: printer.clone() });
                        }
                        let size = [img.width() as usize, img.height() as usize];
                        let image = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                        send(PreviewMsg::Page { id, index, image });
                        true
                    })
                });
                let _ = std::fs::remove_file(&pdf);
                rendered
            })();
            if let Err(error) = result {
                send(PreviewMsg::Failed { id, error });
            }
        });
    }

    pub(super) fn close_print_preview(&mut self) {
        self.preview = None;
        // Stops a preview that is still rendering.
        self.preview_gen.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn preview_msg(&mut self, ctx: &egui::Context, msg: PreviewMsg) {
        let Some(p) = &mut self.preview else { return };
        match msg {
            PreviewMsg::Layout { id, pages, paper, printer } if id == p.id => {
                p.count = Some(pages);
                p.pages.resize_with(pages as usize, || None);
                p.paper = paper;
                p.printer = printer;
            }
            PreviewMsg::Page { id, index, image } if id == p.id => {
                if p.page_size.is_none() {
                    p.page_size = Some(vec2(image.size[0] as f32, image.size[1] as f32) / p.scale);
                }
                let texture = ctx.load_texture(format!("print-preview-{id}-{index}"), image, egui::TextureOptions::LINEAR);
                if let Some(slot) = p.pages.get_mut(index as usize) {
                    *slot = Some(texture);
                }
            }
            PreviewMsg::Failed { id, error } if id == p.id => p.error = Some(error),
            _ => {} // from an earlier preview
        }
    }

    pub(super) fn print_preview_ui(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.preview else { return };
        let screen = ctx.content_rect().size();
        let (mut close, mut print) = (false, false);
        let modal = egui::Modal::new(Id::unique("print-preview")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            let width = (screen.x - 80.0).max(320.0);
            let height = (screen.y - 140.0).max(200.0);
            ui.set_width(width);
            let weak = ui.visuals().weak_text_color();

            ui.horizontal(|ui| {
                ui.heading("Print preview");
                if !p.paper.is_empty() {
                    ui.label(RichText::new(format!("{} · {}", p.paper, p.printer)).color(weak));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    let ready = p.error.is_none() && p.count.is_some();
                    if ui
                        .add_enabled(ready, egui::Button::new(RichText::new("🖶 Print…").strong()))
                        .on_hover_text("Choose a printer and print")
                        .clicked()
                    {
                        print = true;
                    }
                    ui.separator();
                    let zoom = p.zoom.unwrap_or(p.fit);
                    if ui.button("+").on_hover_text("Zoom in").clicked() {
                        p.zoom = Some((zoom * ZOOM_STEP).min(4.0));
                    }
                    ui.label(format!("{:.0} %", zoom * 100.0));
                    if ui.button("−").on_hover_text("Zoom out").clicked() {
                        p.zoom = Some((zoom / ZOOM_STEP).max(0.1));
                    }
                    if ui.add(egui::Button::selectable(p.zoom.is_none(), "Whole page")).clicked() {
                        p.zoom = None;
                    }
                });
            });
            ui.add_space(4.0);

            let backdrop = if ui.visuals().dark_mode { Color32::from_gray(28) } else { Color32::from_gray(212) };
            egui::Frame::NONE.fill(backdrop).corner_radius(4).show(ui, |ui| {
                ui.set_min_size(vec2(ui.available_width(), height));
                if let Some(error) = &p.error {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new(format!("Could not prepare the preview.\n{error}")).color(ui.visuals().error_fg_color));
                    });
                    return;
                }
                let (Some(count), Some(page)) = (p.count, p.page_size) else {
                    ui.centered_and_justified(|ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spinner();
                            ui.label("Laying out the pages…");
                        });
                    });
                    return;
                };
                // "Whole page": the largest size that shows a full page, at most real size.
                p.fit = ((ui.available_width() - 48.0) / page.x).min((height - 56.0) / page.y).clamp(0.1, 1.0);
                let size = page * p.zoom.unwrap_or(p.fit);
                ScrollArea::both().auto_shrink(false).max_height(height).show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(16.0);
                        for (i, texture) in p.pages.iter().enumerate() {
                            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                            if ui.is_rect_visible(rect) {
                                let painter = ui.painter();
                                painter.rect_filled(rect.translate(vec2(2.0, 3.0)), 0.0, Color32::from_black_alpha(60));
                                painter.rect_filled(rect, 0.0, Color32::WHITE);
                                match texture {
                                    Some(t) => {
                                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                                        painter.image(t.id(), rect, uv, Color32::WHITE);
                                    }
                                    None => {
                                        ui.put(Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), egui::Spinner::new());
                                    }
                                }
                            }
                            ui.label(RichText::new(format!("Page {} of {count}", i + 1)).small().color(weak));
                            ui.add_space(12.0);
                        }
                    });
                });
            });
        });
        if modal.should_close() || print {
            close = true;
        }
        if close {
            self.close_print_preview();
        }
        if print {
            self.print(ctx);
        }
    }
}
