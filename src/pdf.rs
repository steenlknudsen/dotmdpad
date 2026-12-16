//! PDF export (desktop) using an installed Chromium-based browser in headless mode.
//!
//! The browser renders the same print-ready HTML that "Print" uses, so the PDF looks exactly
//! like a printed page: real fonts, tables, images, syntax highlighting and page breaks.
//! Microsoft Edge ships with Windows; on macOS and Linux, Chrome, Chromium, Edge or Brave work.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Give up entirely after this long.
const TIMEOUT: Duration = Duration::from_secs(90);
/// How long to keep waiting for the PDF after the launched process has exited.
const PRODUCE_GRACE: Duration = Duration::from_secs(30);

/// Candidate browser executables for this platform, in order of preference.
fn candidates() -> Vec<PathBuf> {
    let mut list = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let roots = [env("ProgramFiles(x86)"), env("ProgramFiles"), env("LOCALAPPDATA")];
        for root in roots.into_iter().flatten() {
            for rel in [
                r"Microsoft\Edge\Application\msedge.exe",
                r"Google\Chrome\Application\chrome.exe",
                r"Chromium\Application\chrome.exe",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ] {
                list.push(root.join(rel));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let apps = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Chromium.app/Contents/MacOS/Chromium",
            "Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Applications"));
        }
        for root in &roots {
            for app in apps {
                list.push(root.join(app));
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
            "brave-browser",
        ];
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                for name in names {
                    list.push(dir.join(name));
                }
            }
        }
    }

    list
}

/// Find a browser that can render PDFs.
pub fn find_browser() -> Option<PathBuf> {
    candidates().into_iter().find(|p| p.is_file())
}

/// A temporary folder that is removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        let unique = format!(
            "dotmdpad-pdf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        );
        let dir = std::env::temp_dir().join(unique);
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&dir)
        };
        #[cfg(not(unix))]
        let created = std::fs::create_dir(&dir);
        created.map_err(|e| format!("Could not create a temporary folder: {e}"))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // The browser may still hold its profile for a moment; retry briefly.
        for _ in 0..10 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if s.starts_with('/') { "file://" } else { "file:///" });
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => url.push(b as char),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// Render `html` to a PDF file at `out` using `browser`. Blocks until done (run it on a thread).
pub fn html_to_pdf(browser: &Path, html: &str, out: &Path) -> Result<(), String> {
    let tmp = TempDir::new()?;
    let page = tmp.0.join("document.html");
    let pdf = tmp.0.join("document.pdf");
    std::fs::write(&page, html).map_err(|e| format!("Could not prepare the PDF: {e}"))?;

    let mut cmd = Command::new(browser);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--blink-settings=scriptEnabled=false")
        .arg("--no-pdf-header-footer")
        .arg("--print-to-pdf-no-header")
        .arg(format!("--user-data-dir={}", tmp.0.join("profile").display()))
        .arg(format!("--print-to-pdf={}", pdf.display()))
        .arg(file_url(&page))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let browser_name = browser.file_stem().map_or_else(|| "browser".into(), |s| s.to_string_lossy().into_owned());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start {browser_name} to create the PDF: {e}"))?;
    // Don't rely on the process exiting: some browsers (e.g. Edge on Windows) hand the work to a
    // child process and the launcher exits immediately. Instead, wait until the PDF exists and
    // its size has stopped changing.
    let started = Instant::now();
    let mut exited_at: Option<Instant> = None;
    let mut last_size = 0u64;
    let mut stable_polls = 0;
    loop {
        if exited_at.is_none() && matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            exited_at = Some(Instant::now());
        }
        let size = std::fs::metadata(&pdf).map(|m| m.len()).unwrap_or(0);
        if size > 0 && size == last_size {
            stable_polls += 1;
            if stable_polls >= 5 {
                break;
            }
        } else {
            stable_polls = 0;
        }
        last_size = size;

        let gave_up = exited_at.is_some_and(|t| t.elapsed() > PRODUCE_GRACE) && size == 0;
        if gave_up || started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if gave_up {
                format!("{browser_name} did not produce a PDF. Try File → Print and choose “Save as PDF” instead.")
            } else {
                "Creating the PDF took too long and was cancelled.".to_owned()
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Give the browser a moment to shut down so its temporary profile can be removed.
    let shutdown = Instant::now();
    while exited_at.is_none() && shutdown.elapsed() < Duration::from_secs(5) {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Copy rather than letting the browser write the destination directly: sandboxed browsers
    // (e.g. Snap or Flatpak packages) may not be allowed to write there.
    std::fs::copy(&pdf, out).map_err(|e| format!("Could not save {}: {e}", out.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_are_absolute_and_encoded() {
        #[cfg(windows)]
        assert_eq!(file_url(Path::new(r"C:\Temp dir\a.html")), "file:///C:/Temp%20dir/a.html");
        #[cfg(not(windows))]
        assert_eq!(file_url(Path::new("/tmp/a b.html")), "file:///tmp/a%20b.html");
    }

    /// Renders a real PDF with the installed browser. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs an installed Chromium-based browser"]
    fn renders_pdf_with_installed_browser() {
        let browser = find_browser().expect("no Chromium-based browser installed");
        let html = crate::export::standalone_html(
            "# PDF test\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
            &crate::export::PageOptions { title: "PDF test", base_url: None, auto_print_nonce: None, page_size: Some("A4") },
        );
        let tmp = TempDir::new().unwrap();
        let out = tmp.0.join("out.pdf");
        html_to_pdf(&browser, &html, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"%PDF"), "not a PDF");
    }
}
