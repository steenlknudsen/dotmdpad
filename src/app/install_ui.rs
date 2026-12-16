//! *Help → Install on This PC…* (Windows): the same program file installs itself.

use egui::{Align, Id, Layout, RichText};

use super::{DotMdPadApp, dialog_frame};
use crate::install;

pub enum InstallDialog {
    Ask,
    Done,
    Failed(String),
}

impl DotMdPadApp {
    /// Should the app offer to install itself? (Not when this is the installed copy.)
    pub(super) fn can_install(&self) -> bool {
        install::Layout::standard().is_some_and(|layout| !install::running_installed(&layout))
    }

    pub(super) fn install_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.install_dialog else { return };
        let Some(layout) = install::Layout::standard() else {
            self.install_dialog = None;
            return;
        };
        let mut next: Option<Option<InstallDialog>> = None;
        let installed_before = install::is_installed(&layout);
        let modal = egui::Modal::new(Id::unique("install")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(460.0);
            match dialog {
                InstallDialog::Ask => {
                    ui.heading(if installed_before { "Update the installed dotMDpad" } else { "Install dotMDpad on this PC" });
                    ui.add_space(6.0);
                    for line in [
                        format!("Copies dotMDpad to {}", layout.program_dir.display()),
                        "Adds dotMDpad to the Start menu".to_owned(),
                        "Opens Markdown (.md) files with a double-click or Open with".to_owned(),
                        "Can be removed again in Settings › Apps".to_owned(),
                    ] {
                        ui.label(format!("•  {line}"));
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("For you only, without administrator rights. Your documents and settings stay as they are.")
                            .color(ui.visuals().weak_text_color()),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        let label = if installed_before { "Update" } else { "Install" };
                        if ui.button(RichText::new(label).strong()).clicked() {
                            let result = std::env::current_exe()
                                .map_err(|e| e.to_string())
                                .and_then(|me| install::install(&layout, &me));
                            next = Some(Some(match result {
                                Ok(()) => InstallDialog::Done,
                                Err(e) => InstallDialog::Failed(e),
                            }));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Cancel").clicked() {
                                next = Some(None);
                            }
                        });
                    });
                }
                InstallDialog::Done => {
                    ui.heading("dotMDpad is installed");
                    ui.add_space(6.0);
                    ui.label("You'll find it in the Start menu. Next time, start it from there.");
                    ui.label(
                        "To open Markdown files with a double-click, choose dotMDpad as the default app for .md files \
                         (Windows asks you to confirm that yourself).",
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Choose Default App…").strong()).clicked() {
                            if let Err(e) = install::open_default_apps_settings() {
                                next = Some(Some(InstallDialog::Failed(e)));
                            } else {
                                next = Some(None);
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Done").clicked() {
                                next = Some(None);
                            }
                        });
                    });
                }
                InstallDialog::Failed(error) => {
                    ui.heading("Installation failed");
                    ui.add_space(6.0);
                    ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
                    ui.add_space(12.0);
                    if ui.button("Close").clicked() {
                        next = Some(None);
                    }
                }
            }
        });
        if modal.should_close() && next.is_none() {
            next = Some(None);
        }
        if let Some(next) = next {
            self.install_dialog = next;
        }
    }
}
