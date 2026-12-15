//! Native desktop implementation (Windows, Linux, macOS).

use std::path::{Path, PathBuf};

use super::{MARKDOWN_EXTENSIONS, sanitize_file_stem};

fn markdown_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .add_filter("Markdown", MARKDOWN_EXTENSIONS)
        .add_filter("All files", &["*"])
}

/// Show an "Open" dialog.
pub fn pick_open(start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = markdown_dialog().set_title("Open Markdown file");
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_file()
}

/// Show a "Save As" dialog for a Markdown file. Adds `.md` if no extension was given.
pub fn pick_save(suggested_name: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = markdown_dialog().set_title("Save Markdown file").set_file_name(suggested_name);
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    let mut path = dialog.save_file()?;
    if path.extension().is_none() {
        path.set_extension("md");
    }
    Some(path)
}

/// Show a "Save As" dialog for an export (`format` is e.g. "PDF document", `ext` e.g. "pdf").
pub fn pick_save_export(stem: &str, format: &str, ext: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(format!("Export as {format}"))
        .add_filter(format, &[ext])
        .set_file_name(format!("{}.{ext}", sanitize_file_stem(stem)));
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    let mut path = dialog.save_file()?;
    if path.extension().is_none() {
        path.set_extension(ext);
    }
    Some(path)
}

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("Could not open {}: {e}", path.display()))
}

pub fn write(path: &Path, contents: impl AsRef<[u8]>) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// Load an image referenced from a Markdown document (for embedding in exports).
/// Relative paths are resolved against the document's folder; remote URLs are not fetched.
pub fn read_image(document: Option<&Path>, url: &str) -> Option<Vec<u8>> {
    if url.contains("://") && !url.starts_with("file://") || url.starts_with("data:") {
        return None;
    }
    let raw = url.strip_prefix("file://").unwrap_or(url);
    let candidates = [raw.to_owned(), super::percent_decode(raw)];
    for candidate in candidates {
        // file:///C:/x on Windows -> C:/x
        let candidate = if cfg!(windows) && candidate.starts_with('/') && candidate.get(2..3) == Some(":") {
            candidate[1..].to_owned()
        } else {
            candidate
        };
        let path = Path::new(&candidate);
        let full = if path.is_absolute() { path.to_path_buf() } else { document?.parent()?.join(path) };
        if let Ok(bytes) = std::fs::read(&full) {
            return Some(bytes);
        }
    }
    None
}

/// Write a print-ready HTML page to the temp folder and open it in the default browser,
/// which shows its print dialog (including "Save as PDF").
pub fn print(html: &str, stem: &str) -> Result<String, String> {
    let dir = std::env::temp_dir().join("dotmdpad");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not prepare printing: {e}"))?;
    let path = dir.join(format!("{}-print.html", sanitize_file_stem(stem)));
    std::fs::write(&path, html).map_err(|e| format!("Could not prepare printing: {e}"))?;
    open::that_detached(&path).map_err(|e| format!("Could not open the browser for printing: {e}"))?;
    Ok("Print preview opened in your browser".to_owned())
}

/// Show a file in the system file manager (selected, where the platform supports that).
pub fn reveal(path: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("Could not show {} in the file manager: {e}", path.display());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer wants `/select,"C:\path with spaces\file.md"` as one argument, unescaped.
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
            .map_err(failed)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg("-R").arg(path).spawn().map(drop).map_err(failed)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let folder = path.parent().unwrap_or(path);
        open::that_detached(folder).map_err(failed)
    }
}

/// A random-enough token for the print page's Content-Security-Policy nonce.
pub fn nonce() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut h = RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    format!("{:016x}", h.finish())
}

/// Folder of a file as a `file:///…/` URL. Used to resolve relative images and links,
/// both in the preview (egui's file loader) and in printed/exported pages.
pub fn base_url_for(path: Option<&Path>) -> Option<String> {
    let dir = path?.parent()?;
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    Some(super::dir_to_file_url(&dir.to_string_lossy()))
}
