//! Platform specific functionality: file dialogs, file IO and printing.
//!
//! * Native (Windows, Linux, macOS): real files, OS dialogs; printing opens a print-ready
//!   page in the default browser (which also offers "Save as PDF"). Windows can also print
//!   directly, see `crate::winprint`.
//! * Web: files are read via the browser's file picker and "saved" as downloads;
//!   printing uses a hidden, sandboxed iframe.

use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::*;

/// Results of asynchronous platform operations, delivered to the app through a channel.
#[allow(dead_code)] // each variant is only constructed on some platforms
pub enum Msg {
    Opened { name: String, path: Option<PathBuf>, bytes: Vec<u8> },
    /// A background task finished successfully (shown as a notification).
    Info(String),
    Error(String),
    /// Progress of a print preview (Windows).
    Preview(PreviewMsg),
    /// Another launch of dotMDpad asked this window to open these files (none: just show it).
    OpenFiles(Vec<PathBuf>),
}

/// Print preview progress, tagged with the preview's id so stale results are ignored.
#[allow(dead_code)] // only constructed on Windows
pub enum PreviewMsg {
    /// The document has been laid out for this paper.
    Layout { id: u64, pages: u32, paper: String, printer: String },
    Page { id: u64, index: u32, image: egui::ColorImage },
    Failed { id: u64, error: String },
}

/// Decode `%XX` escapes (invalid escapes are kept as-is).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mkdn", "mdx", "txt"];

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
/// Percent-encode a filesystem path into a `file://` URL for a directory (ends with `/`).
pub fn dir_to_file_url(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    let mut is_unc = false;
    if normalized.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("//?/unc/")) {
        normalized = normalized[8..].to_owned();
        is_unc = !normalized.trim_end_matches('/').is_empty();
    } else if let Some(rest) = normalized.strip_prefix("//?/") {
        normalized = rest.to_owned();
    } else if let Some(rest) = normalized.strip_prefix("//")
        && !rest.is_empty()
        && !rest.starts_with('/')
    {
        normalized = rest.to_owned();
        is_unc = true;
    }

    let trimmed = normalized.trim_end_matches('/');
    let mut url = String::from("file://");
    if !is_unc && !trimmed.starts_with('/') {
        url.push('/');
    }
    if trimmed.is_empty() {
        return url;
    }
    for b in trimmed.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => url.push(b as char),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url.push('/');
    url
}

/// Make a string safe to use as a file name.
pub fn sanitize_file_stem(stem: &str) -> String {
    let s: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '_' })
        .collect();
    let s = s.trim().trim_matches('.').to_owned();
    if s.is_empty() { "document".to_owned() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls() {
        assert_eq!(dir_to_file_url(r"C:\Users\Ann Lee\docs"), "file:///C:/Users/Ann%20Lee/docs/");
        assert_eq!(dir_to_file_url(r"\\?\C:\Users\Ann Lee\docs"), "file:///C:/Users/Ann%20Lee/docs/");
        assert_eq!(dir_to_file_url(r"\\server\share\docs"), "file://server/share/docs/");
        assert_eq!(dir_to_file_url(r"\\?\UNC\server\share\docs"), "file://server/share/docs/");
        assert_eq!(dir_to_file_url("/"), "file:///");
        assert_eq!(dir_to_file_url("/home/ann/notes/"), "file:///home/ann/notes/");
        assert_eq!(dir_to_file_url("/tmp/æ#"), "file:///tmp/%C3%A6%23/");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("my%20pic.png"), "my pic.png");
        assert_eq!(percent_decode("%C3%A6%zz%"), "æ%zz%");
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_file_stem("a/b:c"), "a_b_c");
        assert_eq!(sanitize_file_stem("..."), "document");
        assert_eq!(sanitize_file_stem("Mødenoter 2026"), "Mødenoter 2026");
    }
}
