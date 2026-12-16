//! Adding images to a document (desktop): pasted screenshots and dropped image files are
//! stored next to the document and linked with a relative path, so the document's folder
//! stays self-contained (it can be zipped, synced or committed as a whole).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Folder next to the document where pasted and copied-in images are stored.
pub const IMAGE_DIR: &str = "images";

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];

/// Is this a file that should be inserted as an image (rather than opened as a document)?
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// `![alt](link)`. Links with spaces or parentheses use the `<…>` form CommonMark allows.
pub fn markdown_image(alt: &str, link: &str) -> String {
    let alt: String = alt.chars().filter(|c| !matches!(c, '[' | ']')).collect();
    let link = link.replace('%', "%25").replace('#', "%23").replace('?', "%3F").replace('<', "%3C").replace('>', "%3E");
    if link.contains([' ', '(', ')']) { format!("![{alt}](<{link}>)") } else { format!("![{alt}]({link})") }
}

/// A short alt text from a file name: `team-photo_2024.png` -> `team photo 2024`.
pub fn alt_text(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let words = stem.replace(['-', '_'], " ");
    let alt = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if alt.is_empty() { "image".to_owned() } else { alt }
}

/// The link from `doc_dir` to `target` if `target` is inside `doc_dir` (forward slashes).
pub fn relative_link(doc_dir: &Path, target: &Path) -> Option<String> {
    // Compare canonical paths so `C:\Docs` and `c:\docs\.\x.png` match.
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let rel = canonical(target).strip_prefix(canonical(doc_dir)).ok()?.to_path_buf();
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A file name that is safe everywhere and easy to link: spaces become dashes.
fn tidy_file_name(path: &Path) -> (String, String) {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = crate::platform::sanitize_file_stem(&stem).split_whitespace().collect::<Vec<_>>().join("-");
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "png".to_owned());
    (stem, ext)
}

/// `dir/stem.ext`, or `dir/stem-2.ext`, `dir/stem-3.ext`… if that already exists.
fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{stem}-{n}.{ext}"))).find(|p| !p.exists()).expect("some free name")
}

/// What happened to a dropped image.
#[derive(Debug, PartialEq, Eq)]
pub struct Added {
    /// The Markdown to insert.
    pub markdown: String,
    /// Where it was copied to, relative to the document (`None` if linked in place).
    pub copied_to: Option<String>,
}

/// Link an image file from the document. Images already inside the document's folder are
/// linked where they are; others are copied into `images/` first.
pub fn add_file(doc_dir: &Path, source: &Path) -> Result<Added, String> {
    let alt = alt_text(source);
    if let Some(link) = relative_link(doc_dir, source) {
        return Ok(Added { markdown: markdown_image(&alt, &link), copied_to: None });
    }
    let dir = doc_dir.join(IMAGE_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let (stem, ext) = tidy_file_name(source);
    let dest = unique_path(&dir, &stem, &ext);
    std::fs::copy(source, &dest).map_err(|e| format!("Could not copy {}: {e}", source.display()))?;
    let link = relative_link(doc_dir, &dest).unwrap_or_else(|| format!("{IMAGE_DIR}/{stem}.{ext}"));
    Ok(Added { markdown: markdown_image(&alt, &link), copied_to: Some(link) })
}

/// Save a pasted image as a PNG in `images/` and return the Markdown that shows it.
pub fn add_pasted(doc_dir: &Path, image: &egui::ColorImage, now: SystemTime) -> Result<Added, String> {
    let [w, h] = image.size;
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let buffer = image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("The pasted image is empty.")?;
    let dir = doc_dir.join(IMAGE_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let dest = unique_path(&dir, &format!("image-{}", timestamp(now)), "png");
    buffer
        .save_with_format(&dest, image::ImageFormat::Png)
        .map_err(|e| format!("Could not save the image to {}: {e}", dest.display()))?;
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let link = format!("{IMAGE_DIR}/{name}");
    Ok(Added { markdown: markdown_image("image", &link), copied_to: Some(link) })
}

/// `20261120-081502` (UTC) for file names that sort by time.
fn timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("dotmdpad-images-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn image_extensions() {
        assert!(is_image(Path::new("a.png")));
        assert!(is_image(Path::new("C:/x/Photo.JPEG")));
        assert!(is_image(Path::new("logo.svg")));
        assert!(!is_image(Path::new("notes.md")));
        assert!(!is_image(Path::new("png")));
    }

    #[test]
    fn markdown_image_escapes_awkward_links() {
        assert_eq!(markdown_image("cat", "images/cat.png"), "![cat](images/cat.png)");
        assert_eq!(markdown_image("my cat", "images/my cat.png"), "![my cat](<images/my cat.png>)");
        assert_eq!(markdown_image("x", "a(1).png"), "![x](<a(1).png>)");
        assert_eq!(markdown_image("[x]", "a<b>.png"), "![x](a%3Cb%3E.png)");
    }

    #[test]
    fn alt_text_from_file_names() {
        assert_eq!(alt_text(Path::new("team-photo_2024.png")), "team photo 2024");
        assert_eq!(alt_text(Path::new("---.png")), "image");
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(SystemTime::UNIX_EPOCH), "19700101-000000");
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_795_163_702); // 2026-11-20 08:35:02 UTC
        assert_eq!(timestamp(t), "20261120-083502");
        let leap = SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(timestamp(leap), "20000229-000000");
    }

    #[test]
    fn files_inside_the_folder_are_linked_in_place() {
        let tmp = TempDir::new("inside");
        std::fs::create_dir_all(tmp.0.join("pics")).unwrap();
        let img = tmp.0.join("pics").join("Chart 1.png");
        std::fs::write(&img, b"png").unwrap();
        let added = add_file(&tmp.0, &img).unwrap();
        assert_eq!(added, Added { markdown: "![Chart 1](<pics/Chart 1.png>)".into(), copied_to: None });
    }

    #[test]
    fn files_elsewhere_are_copied_into_images() {
        let docs = TempDir::new("docs");
        let other = TempDir::new("other");
        let src = other.0.join("Team Photo (final).JPG");
        std::fs::write(&src, b"jpg").unwrap();
        let first = add_file(&docs.0, &src).unwrap();
        assert_eq!(first.copied_to.as_deref(), Some("images/Team-Photo-_final_.jpg"));
        assert_eq!(first.markdown, "![Team Photo (final)](images/Team-Photo-_final_.jpg)");
        assert_eq!(std::fs::read(docs.0.join("images/Team-Photo-_final_.jpg")).unwrap(), b"jpg");
        // A second copy doesn't overwrite the first.
        let second = add_file(&docs.0, &src).unwrap();
        assert_eq!(second.copied_to.as_deref(), Some("images/Team-Photo-_final_-2.jpg"));
    }

    #[test]
    fn pasted_images_are_saved_as_png() {
        let tmp = TempDir::new("pasted");
        let image = egui::ColorImage::from_rgba_unmultiplied([2, 1], &[255, 0, 0, 255, 0, 0, 255, 128]);
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_795_163_702);
        let added = add_pasted(&tmp.0, &image, t).unwrap();
        assert_eq!(added.markdown, "![image](images/image-20261120-083502.png)");
        let saved = image::open(tmp.0.join("images/image-20261120-083502.png")).unwrap().to_rgba8();
        assert_eq!(saved.dimensions(), (2, 1));
        assert_eq!(saved.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(saved.get_pixel(1, 0).0[3], 128, "transparency is kept");
        // Pasting again in the same second gets a new name.
        let again = add_pasted(&tmp.0, &image, t).unwrap();
        assert_eq!(again.copied_to.as_deref(), Some("images/image-20261120-083502-2.png"));
    }
}
