//! Links between notes: finding the links in a document, which files they point to, writing a
//! link from one note to another, and fixing links when a note is renamed.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use pulldown_cmark::{Event, LinkType, Parser, Tag};

/// An inline link (`[text](address)`) in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The whole link, in bytes of the document.
    pub whole: Range<usize>,
    /// The address as written (bytes of the document).
    pub address: Range<usize>,
    /// The address, unescaped.
    pub dest: String,
}

/// The inline links of a document, in order (not images, autolinks or reference links).
pub fn links(markdown: &str) -> Vec<Link> {
    let mut out = Vec::new();
    for (event, range) in Parser::new_ext(markdown, crate::export::markdown_options()).into_offset_iter() {
        if let Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, .. }) = event
            && let Some(address) = address_range(markdown, range.clone())
        {
            out.push(Link { whole: range, address, dest: dest_url.into_string() });
        }
    }
    out
}

/// Where the address of the inline link `whole` (`[text](address "title")`) is written.
fn address_range(markdown: &str, whole: Range<usize>) -> Option<Range<usize>> {
    let source = &markdown[whole.clone()];
    // Scan past the link text `[...]` (respecting escapes, code spans and nested brackets)
    // so a `](...)` inside the link's title does not fool us.
    let bytes = source.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut i = 1usize;
    let mut bracket_depth = 1usize;
    while i < bytes.len() && bracket_depth > 0 {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                let tick_start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let ticks = i - tick_start;
                let mut found = false;
                while i < bytes.len() {
                    if bytes[i] == b'`' {
                        let close_start = i;
                        while i < bytes.len() && bytes[i] == b'`' {
                            i += 1;
                        }
                        if i - close_start == ticks {
                            found = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !found {
                    i = tick_start + ticks;
                }
            }
            b'[' => {
                bracket_depth += 1;
                i += 1;
            }
            b']' => {
                bracket_depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if bracket_depth != 0 || bytes.get(i) != Some(&b'(') {
        return None;
    }
    let open = i + 1;
    let rest = &source[open..];
    let skipped = rest.len() - rest.trim_start().len();
    let start = open + skipped;
    let rest = &source[start..];
    let len = if let Some(inner) = rest.strip_prefix('<') {
        let mut escaped = false;
        let mut found = None;
        for (idx, c) in inner.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '>' {
                found = Some(idx);
                break;
            }
        }
        found? + 2
    } else {
        // Up to white space or the closing parenthesis (balanced/escaped ones are part of it).
        let mut depth = 0i32;
        let mut escaped = false;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = i;
                    break;
                }
                ')' => depth -= 1,
                c if c.is_whitespace() => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        end
    };
    Some(whole.start + start..whole.start + start + len)
}

/// A web address, e-mail link or other address with a scheme (not a file next to the note).
pub fn is_external(dest: &str) -> bool {
    let trimmed = dest.trim();
    trimmed.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// True if `path` is a Windows UNC / network share path (`\\server\share` or `//server/share`).
pub fn is_unc_path(path: &Path) -> bool {
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), std::path::Prefix::UNC(..) | std::path::Prefix::VerbatimUNC(..))
    {
        return true;
    }
    let raw = path.to_string_lossy();
    raw.starts_with("\\\\") || raw.starts_with("//")
}

/// The file a link from a note in `doc_dir` points to (`None` for web addresses, network shares
/// and links within the same note). `#heading` and `?query` parts are ignored.
pub fn resolve(doc_dir: &Path, dest: &str) -> Option<PathBuf> {
    let trimmed = dest.trim();
    if is_external(trimmed) || trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
        return None;
    }
    let path = trimmed.split(['#', '?']).next().unwrap_or_default();
    if path.is_empty() {
        return None;
    }
    let decoded = percent_decode(path);
    let decoded = decoded.strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(&decoded);
    if decoded.starts_with("//") || decoded.starts_with("\\\\") {
        return None;
    }
    let joined = doc_dir.join(decoded);
    if is_unc_path(&joined) {
        return None;
    }
    Some(normalize(&joined))
}

/// `path` without `.` and `..` parts (without looking at the disk).
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                None | Some(Component::ParentDir | Component::CurDir) => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Are these the same path? Differently cased spellings must resolve to the same entry.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || same_normalized_path(&normalize(a), &normalize(b))
}

fn same_normalized_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    // Filtering potential case aliases first avoids filesystem lookups for unrelated notes.
    let case_variant = a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        || a.to_str().zip(b.to_str()).is_some_and(|(a, b)| {
            (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase()
        });
    case_variant
        && std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// `path` is `dir` or inside it.
fn inside(path: &Path, dir: &Path) -> Option<PathBuf> {
    let (p, d) = (normalize(path), normalize(dir));
    if let Ok(rest) = p.strip_prefix(&d) {
        return Some(rest.to_path_buf());
    }
    let depth = p.components().count().checked_sub(d.components().count())?;
    let prefix = p.ancestors().nth(depth)?;
    // After a rename the old entry may be missing. Its final component must then match
    // exactly, but the filesystem can still verify differently cased parent paths.
    let same_parent_and_name = || {
        prefix.file_name().is_some_and(|name| Some(name) == d.file_name())
            && prefix.parent().zip(d.parent()).is_some_and(|(a, b)| same_normalized_path(a, b))
    };
    if same_normalized_path(prefix, &d) || same_parent_and_name() {
        p.strip_prefix(prefix).ok().map(Path::to_path_buf)
    } else {
        None
    }
}

/// The address for a link from a note in `from_dir` to `target`: relative, with `/`, and
/// characters that would end the link (spaces, brackets) escaped.
pub fn link_to(from_dir: &Path, target: &Path) -> String {
    let (from, target) = (normalize(from_dir), normalize(target));
    let from_parts: Vec<_> = from.components().collect();
    let target_parts: Vec<_> = target.components().collect();
    let common = from_parts.iter().zip(&target_parts).take_while(|(a, b)| a == b).count();
    if common == 0 {
        // Another drive: an absolute link is all that works.
        return percent_encode(&target.to_string_lossy().replace('\\', "/"));
    }
    let mut parts: Vec<String> = vec!["..".to_owned(); from_parts.len() - common];
    parts.extend(target_parts[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    percent_encode(&parts.join("/"))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            _ => out.push(c),
        }
    }
    out
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// Point the links of a note in `doc_dir` that lead to `from` (a file, or a folder and
/// everything in it) at its new place `to`. Returns the new text and how many links changed.
pub fn retarget(markdown: &str, doc_dir: &Path, from: &Path, to: &Path) -> Option<(String, usize)> {
    let mut text = markdown.to_owned();
    let mut changed = 0;
    // From the end, so earlier ranges stay valid.
    for link in links(markdown).into_iter().rev() {
        let Some(target) = resolve(doc_dir, &link.dest) else { continue };
        let Some(rest) = inside(&target, from) else { continue };
        let moved = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
        let fragment = link.dest.find(['#', '?']).map_or("", |i| &link.dest[i..]);
        let address = format!("{}{fragment}", link_to(doc_dir, &moved));
        text.replace_range(link.address.clone(), &address);
        changed += 1;
    }
    (changed > 0).then_some((text, changed))
}

/// The first heading of a note (`# Title`), or its file name without the extension.
pub fn title_of(text: &str, path: &Path) -> String {
    text.lines()
        .take(40)
        .find_map(|l| {
            let t = l.trim_start();
            let hashes = t.chars().take_while(|&c| c == '#').count();
            (1..=6).contains(&hashes).then(|| t[hashes..].trim().trim_end_matches('#').trim().to_owned()).filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
}

/// The link's text as shown, with `[` and `]` escaped.
pub fn escape_text(text: &str) -> String {
    text.replace('[', "\\[").replace(']', "\\]")
}

/// Line number (0-based) of byte `at`.
pub fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_inline_links_and_their_addresses() {
        let md = "See [plan](plan.md), [web](https://x.org \"title\"), [odd](<my notes.md>), \
                  [paren](a(b).md) and ![img](pic.png) <https://auto.link> [ref][r]\n\n[r]: other.md\n";
        let found: Vec<(String, &str)> = links(md).iter().map(|l| (l.dest.clone(), &md[l.address.clone()])).collect();
        assert_eq!(
            found,
            [
                ("plan.md".to_owned(), "plan.md"),
                ("https://x.org".to_owned(), "https://x.org"),
                ("my notes.md".to_owned(), "<my notes.md>"),
                ("a(b).md".to_owned(), "a(b).md"),
            ]
        );
    }

    #[test]
    fn resolves_local_links() {
        let dir = Path::new("/notes/projects");
        assert_eq!(resolve(dir, "plan.md"), Some(PathBuf::from("/notes/projects/plan.md")));
        assert_eq!(resolve(dir, "../ideas/x.md#top"), Some(PathBuf::from("/notes/ideas/x.md")));
        assert_eq!(resolve(dir, "./a%20b.md"), Some(PathBuf::from("/notes/projects/a b.md")));
        assert_eq!(resolve(dir, "<my notes.md>"), Some(PathBuf::from("/notes/projects/my notes.md")));
        assert_eq!(resolve(dir, "https://x.org/a.md"), None);
        assert_eq!(resolve(dir, "mailto:a@b.c"), None);
        assert_eq!(resolve(dir, "#heading"), None);
        assert_eq!(resolve(dir, "//attacker.example/share/a.md"), None);
        assert_eq!(resolve(dir, r"\\attacker.example\share\a.md"), None);
    }

    #[test]
    fn inside_and_retarget_handle_unicode_names_and_roots() {
        assert_eq!(inside(Path::new("/a/İİİ.md"), Path::new("/a")), Some(PathBuf::from("İİİ.md")));
        assert_eq!(inside(Path::new("/noté/İstanbul.md"), Path::new("/noté")), Some(PathBuf::from("İstanbul.md")));
        assert_eq!(inside(Path::new("/notes/İstanbul/a.md"), Path::new("/notes")), Some(PathBuf::from("İstanbul/a.md")));
        assert_eq!(inside(Path::new("/notes/ẞ/a.md"), Path::new("/notes")), Some(PathBuf::from("ẞ/a.md")));
        // Root directories also work.
        assert_eq!(inside(Path::new("/notes/a.md"), Path::new("/")), Some(PathBuf::from("notes/a.md")));
        #[cfg(windows)]
        assert_eq!(inside(Path::new(r"C:\notes\a.md"), Path::new(r"C:\")), Some(PathBuf::from(r"notes\a.md")));

        let (text, n) = retarget(
            "See [city](İstanbul/guide.md).",
            Path::new("/notes"),
            Path::new("/notes/İstanbul"),
            Path::new("/notes/Ankara"),
        )
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(text, "See [city](Ankara/guide.md).");
    }

    #[test]
    fn links_between_folders() {
        assert_eq!(link_to(Path::new("/n/projects"), Path::new("/n/projects/plan.md")), "plan.md");
        assert_eq!(link_to(Path::new("/n/projects"), Path::new("/n/ideas/big idea.md")), "../ideas/big%20idea.md");
        assert_eq!(link_to(Path::new("/n"), Path::new("/n/a/b/c (draft).md")), "a/b/c%20%28draft%29.md");
        // And back again.
        let dir = Path::new("/n/projects");
        let target = Path::new("/n/ideas/big idea (2).md");
        assert_eq!(resolve(dir, &link_to(dir, target)), Some(target.to_path_buf()));
    }

    #[test]
    fn case_variants_only_match_when_the_filesystem_resolves_them() {
        let dir = tempfile::tempdir().unwrap();
        let upper = dir.path().join("Note.md");
        let lower = dir.path().join("note.md");
        std::fs::write(&upper, "upper").unwrap();
        if lower.exists() {
            assert!(same_file(&upper, &lower), "both spellings open the same path");
        } else {
            std::fs::write(&lower, "lower").unwrap();
            assert!(!same_file(&upper, &lower), "case variants can be distinct files");
        }

        let moved = dir.path().join("Moved.md");
        std::fs::rename(&upper, &moved).unwrap();
        assert!(!same_file(&upper, &lower), "a missing spelling is not an alias");
        let md = "[upper](Note.md) [lower](note.md)";
        let (text, changed) = retarget(md, dir.path(), &upper, &moved).unwrap();
        assert_eq!((text.as_str(), changed), ("[upper](Moved.md) [lower](note.md)", 1));
    }

    #[test]
    fn retarget_checks_parent_casing_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Notes");
        std::fs::create_dir(&folder).unwrap();
        let old = folder.join("Old.md");
        let new = folder.join("New.md");
        std::fs::write(&new, "moved").unwrap();
        let md = "[note](notes/Old.md)";
        let result = retarget(md, dir.path(), &old, &new);
        if dir.path().join("notes").exists() {
            assert_eq!(result, Some(("[note](Notes/New.md)".into(), 1)));
        } else {
            assert_eq!(result, None);
        }
    }

    #[test]
    fn relative_links_preserve_differently_cased_directory_names() {
        let from = Path::new("/notes/Projects");
        let target = Path::new("/notes/projects/plan.md");
        assert_eq!(resolve(from, &link_to(from, target)), Some(target.to_path_buf()));
    }

    #[test]
    fn renaming_a_note_updates_links_to_it() {
        let dir = Path::new("/n/projects");
        let md = "A [plan](plan.md#goals), [same](./plan.md), [other](other.md), [web](https://x.org/plan.md).\n";
        let (text, n) = retarget(md, dir, Path::new("/n/projects/plan.md"), Path::new("/n/projects/roadmap.md")).unwrap();
        assert_eq!(n, 2);
        assert_eq!(text, "A [plan](roadmap.md#goals), [same](roadmap.md), [other](other.md), [web](https://x.org/plan.md).\n");
        assert_eq!(retarget(md, dir, Path::new("/n/projects/nothing.md"), Path::new("/n/x.md")), None);

        // A renamed folder moves the links into it.
        let md = "[m](../meetings/monday.md) and [t](../meetings/sub/tuesday.md)";
        let (text, n) = retarget(md, dir, Path::new("/n/meetings"), Path::new("/n/minutes")).unwrap();
        assert_eq!(n, 2);
        assert_eq!(text, "[m](../minutes/monday.md) and [t](../minutes/sub/tuesday.md)");
        // Not a folder whose name only starts the same way.
        let md = "[x](../meetings-old/a.md)";
        assert_eq!(retarget(md, dir, Path::new("/n/meetings"), Path::new("/n/minutes")), None);
    }

    #[test]
    fn titles() {
        assert_eq!(title_of("\n# Weekly plan #\n\ntext", Path::new("/x/plan.md")), "Weekly plan");
        assert_eq!(title_of("no heading", Path::new("/x/my-plan.md")), "my-plan");
        assert_eq!(escape_text("a [b] c"), "a \\[b\\] c");
        assert_eq!(line_of("a\nb\nc", 4), 2);
    }

    #[test]
    fn normalize_and_address_range_handle_parent_dirs_and_titles() {
        assert_eq!(normalize(Path::new("../../a.md")), Path::new("../../a.md"));
        assert_eq!(normalize(Path::new("/../a.md")), Path::new("/a.md"));
        let md = "[Plan](plan.md \"see [other](x)\") and [a ` b](other.md)";
        let found = links(md);
        assert_eq!(found.len(), 2);
        assert_eq!(&md[found[0].address.clone()], "plan.md");
        assert_eq!(&md[found[1].address.clone()], "other.md");
    }
}
