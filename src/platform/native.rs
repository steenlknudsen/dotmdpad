//! Native desktop implementation (Windows, Linux, macOS).

use std::io::Read as _;
use std::path::{Path, PathBuf};

use super::{MARKDOWN_EXTENSIONS, sanitize_file_stem};

const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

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

pub fn write(path: &Path, contents: impl AsRef<[u8]>) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// Load an image referenced from a Markdown document (for embedding in exports).
/// Only relative paths that stay within the document's folder are read; remote URLs,
/// `file:` URIs, absolute paths, UNC shares and parent traversals are rejected.
pub fn read_image(document: Option<&Path>, url: &str) -> Option<Vec<u8>> {
    if url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with(['/', '\\']) || is_windows_drive_path(trimmed) {
        return None;
    }
    // Reject any URI with a scheme (`http:`, `https:`, `data:`, `file:`, `smb:`, etc.).
    if trimmed.split(['/', '?', '#']).next().is_some_and(|head| head.contains(':')) {
        return None;
    }
    let parent = document?.parent()?;
    let dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let doc_dir = std::fs::canonicalize(dir).ok()?;
    let raw = trimmed.split(['#', '?']).next().unwrap_or_default();
    let candidates = [raw.to_owned(), super::percent_decode(raw)];
    for candidate in candidates {
        if candidate.is_empty()
            || candidate.starts_with(['/', '\\'])
            || is_windows_drive_path(&candidate)
            || candidate.split(['/', '\\']).any(|seg| seg == "..")
        {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(doc_dir.join(&candidate)) else { continue };
        if !canonical.starts_with(&doc_dir) {
            continue;
        }
        let Ok(file) = std::fs::File::open(&canonical) else { continue };
        if !file.metadata().ok().is_some_and(|m| m.is_file()) {
            continue;
        }
        let mut bytes = Vec::new();
        if file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes).is_ok() && bytes.len() as u64 <= MAX_IMAGE_BYTES {
            return Some(bytes);
        }
    }
    None
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_image_allows_relative_and_blocks_traversal_unc_and_schemes() {
        let dir = std::env::temp_dir().join(format!("dotmdpad-read-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("notes");
        std::fs::create_dir_all(sub.join("images")).unwrap();
        let doc = sub.join("note.md");
        std::fs::write(&doc, "").unwrap();
        std::fs::write(sub.join("images/my pic.png"), b"png").unwrap();
        std::fs::write(dir.join("outside.png"), b"secret").unwrap();

        assert_eq!(read_image(Some(&doc), "images/my%20pic.png").as_deref(), Some(b"png".as_slice()));
        assert!(read_image(Some(&doc), "../outside.png").is_none());
        assert!(read_image(Some(&doc), "%2e%2e/outside.png").is_none());
        assert!(read_image(Some(&doc), "file:///etc/passwd").is_none());
        assert!(read_image(Some(&doc), "//attacker.example/share/x.png").is_none());
        assert!(read_image(Some(&doc), r"\\attacker.example\share\x.png").is_none());
        assert!(read_image(Some(&doc), "C:/Windows/win.ini").is_none());
        assert!(read_image(Some(&doc), "DATA:image/png;base64,AA==").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
