//! dotMDpad: a friendly, cross-platform Markdown viewer and editor.
//!
//! Native: `cargo run --release [file.md …]`
//!         Options: `--new-window` (don't hand the files to a running dotMDpad);
//!         Windows: `--install` / `--uninstall` (for the current user, no admin rights needed).
//! Web:    `trunk serve` (see README.md)

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window on Windows release builds

mod app;
mod autoformat;
mod document;
mod editing;
mod export;
mod find;
mod highlight;
#[cfg(any(test, not(target_arch = "wasm32")))]
mod icon;
#[cfg(not(target_arch = "wasm32"))]
mod history;
#[cfg(not(target_arch = "wasm32"))]
mod html_to_md;
#[cfg(not(target_arch = "wasm32"))]
mod images;
mod odt;
mod outline;
#[cfg(not(target_arch = "wasm32"))]
mod pdf;
mod platform;
mod preview_map;
#[cfg(windows)]
mod install;
#[cfg(not(target_arch = "wasm32"))]
mod recovery;
mod samples;
mod settings;
#[cfg(not(target_arch = "wasm32"))]
mod links;
#[cfg(not(target_arch = "wasm32"))]
mod spell;
#[cfg(not(target_arch = "wasm32"))]
mod dictionaries;
#[cfg(not(target_arch = "wasm32"))]
mod workspace;
#[cfg(not(target_arch = "wasm32"))]
mod single_instance;
#[cfg(windows)]
mod winprint;

use app::DotMdPadApp;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    env_logger::init();

    // Files to open ("Open with…", double-click, `dotmdpad a.md b.md`) and options.
    let mut files = Vec::new();
    let mut new_window = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--new-window") => new_window = true,
            #[cfg(windows)]
            Some("--install") => return windows_setup(true),
            #[cfg(windows)]
            Some("--uninstall") => return windows_setup(false),
            _ => files.push(std::path::PathBuf::from(arg)),
        }
    }

    // One window for all documents: if dotMDpad is already running, it opens the files.
    let data_dir = eframe::storage_dir("dotmdpad");
    let instance = match (&data_dir, new_window) {
        (Some(dir), false) => match single_instance::start(dir, &files) {
            Ok(single_instance::Start::Forwarded) => {
                single_instance::allow_focus_transfer();
                return Ok(());
            }
            Ok(single_instance::Start::Primary(primary)) => Some(primary),
            Err(e) => {
                log::warn!("Could not check for a running dotMDpad: {e}");
                None
            }
        },
        _ => None,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("dotMDpad")
            .with_app_id("dotmdpad")
            .with_decorations(false)
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([520.0, 360.0])
            .with_icon(icon::icon_data())
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "dotMDpad",
        options,
        Box::new(move |cc| Ok(Box::new(DotMdPadApp::new(cc, files, instance)))),
    )
}

/// `--install` / `--uninstall`: run the setup and report the result in a message box.
#[cfg(windows)]
fn windows_setup(installing: bool) -> eframe::Result {
    let report = |ok: bool, text: String| {
        rfd::MessageDialog::new()
            .set_title("dotMDpad")
            .set_description(text)
            .set_level(if ok { rfd::MessageLevel::Info } else { rfd::MessageLevel::Error })
            .show();
        if !ok {
            std::process::exit(1);
        }
    };
    let Some(layout) = install::Layout::standard() else {
        report(false, "Could not find the folders to install into.".to_owned());
        return Ok(());
    };
    if installing {
        match std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| install::install(&layout, &me)) {
            Ok(()) => report(true, format!("dotMDpad is installed in {}.\n\nYou'll find it in the Start menu.", layout.program_dir.display())),
            Err(e) => report(false, e),
        }
    } else {
        let sure = rfd::MessageDialog::new()
            .set_title("Uninstall dotMDpad")
            .set_description("Remove dotMDpad from this PC? Your documents and settings are not affected.")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if sure == rfd::MessageDialogResult::Yes {
            match install::uninstall(&layout) {
                Ok(()) => report(true, "dotMDpad was removed.".to_owned()),
                Err(e) => report(false, e),
            }
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast;

    console_error_panic_hook::set_once();
    eframe::WebLogger::init(log::LevelFilter::Info).ok();

    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().and_then(|w| w.document()).expect("no document");
        let canvas = document
            .get_element_by_id("dotmdpad_canvas")
            .expect("missing #dotmdpad_canvas")
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .expect("#dotmdpad_canvas is not a canvas");

        let result = eframe::WebRunner::new()
            .start(canvas, eframe::WebOptions::default(), Box::new(|cc| Ok(Box::new(DotMdPadApp::new(cc)))))
            .await;

        if let Some(loading) = document.get_element_by_id("loading") {
            match result {
                Ok(()) => loading.remove(),
                Err(e) => {
                    loading.set_inner_html("<p>dotMDpad failed to start. See the developer console for details.</p>");
                    panic!("Failed to start eframe: {e:?}");
                }
            }
        }
    });
}
