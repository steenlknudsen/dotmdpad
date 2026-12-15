//! Web (WebAssembly) implementation.

use std::sync::mpsc::Sender;

use wasm_bindgen::{JsCast, JsValue};

use super::{MARKDOWN_EXTENSIONS, Msg, sanitize_file_stem};

fn js_err(e: JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

fn document() -> Result<web_sys::Document, String> {
    web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| "No browser document available".to_owned())
}

/// Show the browser's file picker; the result arrives later as [`Msg::Opened`].
pub fn pick_open(tx: Sender<Msg>, ctx: egui::Context) {
    wasm_bindgen_futures::spawn_local(async move {
        let file = rfd::AsyncFileDialog::new()
            .add_filter("Markdown", MARKDOWN_EXTENSIONS)
            .pick_file()
            .await;
        if let Some(file) = file {
            let bytes = file.read().await;
            let _ = tx.send(Msg::Opened { name: file.file_name(), path: None, bytes });
            ctx.request_repaint();
        }
    });
}

/// Read a file dropped onto the page.
pub fn read_dropped(file: egui::DroppedFileHandle, tx: Sender<Msg>, ctx: egui::Context) {
    wasm_bindgen_futures::spawn_local(async move {
        let name = file
            .path()
            .file_name()
            .map_or_else(|| "Dropped.md".to_owned(), |n| n.to_string_lossy().into_owned());
        let msg = match file.bytes_async().await {
            Ok(bytes) => Msg::Opened { name, path: None, bytes },
            Err(e) => Msg::Error(format!("Could not read {name}: {e}")),
        };
        let _ = tx.send(msg);
        ctx.request_repaint();
    });
}

/// Offer `contents` to the user as a file download.
pub fn download(file_name: &str, contents: &str, mime: &str) -> Result<(), String> {
    download_bytes(file_name, contents.as_bytes(), mime)
}

/// Offer binary `contents` to the user as a file download.
pub fn download_bytes(file_name: &str, contents: &[u8], mime: &str) -> Result<(), String> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(contents));
    let props = web_sys::BlobPropertyBag::new();
    props.set_type(mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &props).map_err(js_err)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(js_err)?;

    let doc = document()?;
    let a: web_sys::HtmlAnchorElement = doc.create_element("a").map_err(js_err)?.unchecked_into();
    a.set_href(&url);
    a.set_download(file_name);
    a.style().set_property("display", "none").map_err(js_err)?;
    let body = doc.body().ok_or("No document body")?;
    body.append_child(&a).map_err(js_err)?;
    a.click();
    a.remove();

    // Release the blob a little later so the download has time to start.
    if let Some(window) = web_sys::window() {
        let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 10_000);
    }
    Ok(())
}

/// Print an HTML page using a hidden iframe.
///
/// The iframe is sandboxed (scripts run in an isolated origin), so anything embedded in
/// the Markdown cannot touch the app. The page prints itself on load.
pub fn print(html: &str, _stem: &str) -> Result<String, String> {
    const FRAME_ID: &str = "dotmdpad-print-frame";
    let doc = document()?;
    if let Some(old) = doc.get_element_by_id(FRAME_ID) {
        old.remove();
    }
    let frame: web_sys::HtmlIFrameElement = doc.create_element("iframe").map_err(js_err)?.unchecked_into();
    frame.set_id(FRAME_ID);
    frame.set_attribute("sandbox", "allow-scripts allow-modals").map_err(js_err)?;
    frame.set_attribute("aria-hidden", "true").map_err(js_err)?;
    let style = frame.style();
    for (k, v) in [("position", "fixed"), ("right", "0"), ("bottom", "0"), ("width", "0"), ("height", "0"), ("border", "0")] {
        style.set_property(k, v).map_err(js_err)?;
    }
    frame.set_srcdoc(html);
    doc.body().ok_or("No document body")?.append_child(&frame).map_err(js_err)?;
    Ok("Opening the print dialog…".to_owned())
}

pub fn set_title(title: &str) {
    if let Ok(doc) = document() {
        doc.set_title(title);
    }
}

pub fn nonce() -> String {
    format!("{:016x}", (js_sys::Math::random() * 1e16) as u64)
}

pub fn file_name_for_download(name: &str, ext: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    format!("{}.{ext}", sanitize_file_stem(stem))
}
