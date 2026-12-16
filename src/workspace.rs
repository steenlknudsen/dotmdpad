//! An open folder: the tree of Markdown files in the sidebar, "Go to File" matching and
//! "Find in Folder".

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Files shown in the folder tree (and searched).
const EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mkdn", "mdx", "txt"];
/// Folders that hold tools' files, not documents.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "__pycache__", "bower_components"];
/// Stop scanning after this many directory entries (someone opened their whole drive).
const MAX_ENTRIES: usize = 50_000;
const MAX_DEPTH: usize = 24;
/// Don't search files larger than this.
const MAX_SEARCH_BYTES: u64 = 8 * 1024 * 1024;

pub fn is_document(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// A file or folder in the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    /// `Some` for folders.
    pub children: Option<Vec<Node>>,
}

/// The documents in a folder and its subfolders.
#[derive(Debug, Clone, Default)]
pub struct Folder {
    pub root: PathBuf,
    pub tree: Vec<Node>,
    /// Every document, sorted by path.
    pub files: Vec<PathBuf>,
    /// The folder was too big to scan completely.
    pub truncated: bool,
}

impl Folder {
    /// `path` relative to the root, with `/` separators (for display and matching).
    pub fn relative(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
    }
}

/// Read the folder tree: documents, and the folders that contain some (or nothing at all, so
/// a folder just created shows up). Hidden files and tool folders are left out.
pub fn scan(root: &Path) -> Folder {
    let mut budget = MAX_ENTRIES;
    let mut files = Vec::new();
    let tree = scan_dir(root, 0, &mut budget, &mut files);
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    Folder { root: root.to_path_buf(), tree, files, truncated: budget == 0 }
}

fn scan_dir(dir: &Path, depth: usize, budget: &mut usize, files: &mut Vec<PathBuf>) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut nodes = Vec::new();
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        // `file_type` doesn't follow symbolic links, so linked folders can't loop.
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) || depth >= MAX_DEPTH {
                continue;
            }
            let empty = std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none());
            let children = scan_dir(&path, depth + 1, budget, files);
            if !children.is_empty() || empty {
                nodes.push(Node { name, path, children: Some(children) });
            }
        } else if kind.is_file() && is_document(&path) {
            files.push(path.clone());
            nodes.push(Node { name, path, children: None });
        }
    }
    // Folders first, then files, by name.
    nodes.sort_by(|a, b| {
        b.children.is_some().cmp(&a.children.is_some()).then_with(|| natural_cmp(&a.name, &b.name))
    });
    nodes
}

/// Compare names case-insensitively, with numbers in numeric order ("2" before "10").
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let order = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Go to File
// ---------------------------------------------------------------------------

/// How well `query` matches `path` (a relative path with `/`), or `None` if it doesn't: the
/// query's characters must appear in order. Matches in the file name, at word starts and in
/// runs score higher. Words separated by spaces may match anywhere, in any order.
pub fn fuzzy_score(query: &str, path: &str) -> Option<i64> {
    let mut total = 0;
    for term in query.split_whitespace() {
        total += term_score(term, path)?;
    }
    Some(total - path.len() as i64 / 8)
}

fn term_score(term: &str, path: &str) -> Option<i64> {
    let lower: Vec<char> = path.chars().flat_map(char::to_lowercase).collect();
    let term: Vec<char> = term.chars().flat_map(char::to_lowercase).collect();
    let name_start = lower.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    // Try matching in the file name first: that is what people type.
    if let Some(score) = subsequence_score(&term, &lower, name_start) {
        let name: String = lower[name_start..].iter().collect();
        let prefix: String = term.iter().collect();
        return Some(score + 40 + if name.starts_with(&prefix) { 30 } else { 0 });
    }
    subsequence_score(&term, &lower, 0)
}

fn subsequence_score(term: &[char], text: &[char], from: usize) -> Option<i64> {
    let mut score = 0;
    let mut pos = from;
    let mut prev: Option<usize> = None;
    for &c in term {
        let found = (pos..text.len()).find(|&i| text[i] == c)?;
        score += 1;
        if prev.is_some_and(|p| p + 1 == found) {
            score += 6;
        }
        if found == 0 || matches!(text[found - 1], '/' | '-' | '_' | ' ' | '.') {
            score += 8;
        }
        if let Some(p) = prev {
            score -= (found - p - 1).min(10) as i64;
        }
        prev = Some(found);
        pos = found + 1;
    }
    Some(score)
}

/// The best matches for `query` among `candidates` (label, path), best first. With no query,
/// the candidates in their order.
pub fn best_matches<'a, T>(query: &str, candidates: &'a [(String, T)], max: usize) -> Vec<&'a (String, T)> {
    if query.trim().is_empty() {
        return candidates.iter().take(max).collect();
    }
    let mut scored: Vec<(i64, usize)> =
        candidates.iter().enumerate().filter_map(|(i, (label, _))| fuzzy_score(query, label).map(|s| (s, i))).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(max).map(|(_, i)| &candidates[i]).collect()
}

// ---------------------------------------------------------------------------
// Find in Folder
// ---------------------------------------------------------------------------

/// A match: line and character columns (0-based), and a bounded slice of the line's text.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// Character column in the original line where `text` begins (0 when the full line is kept).
    pub text_start: usize,
}

const MAX_HIT_LINE_BYTES: usize = 512;
const HIT_CONTEXT_BEFORE: usize = 32;
const HIT_CONTEXT_AFTER: usize = 81;
const MAX_HIT_CHARS: usize = 2048;

#[derive(Debug, Clone, PartialEq)]
pub struct FileHits {
    pub path: PathBuf,
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    pub files: Vec<FileHits>,
    pub total: usize,
    /// Stopped at `max_hits`.
    pub truncated: bool,
}

/// Search `files` for `query`. `open` holds the text of documents open with unsaved changes
/// (searched instead of the file on disk). Stops early when `cancel` is set.
pub fn search(
    files: &[PathBuf],
    query: &str,
    case_sensitive: bool,
    open: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    max_hits: usize,
) -> SearchResult {
    let mut result = SearchResult::default();
    if query.is_empty() || max_hits == 0 {
        return result;
    }
    for path in files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let owned;
        let text: &str = match open.get(path) {
            Some(text) => {
                if text.len() as u64 > MAX_SEARCH_BYTES {
                    continue;
                }
                text.as_str()
            }
            None => {
                if std::fs::metadata(path).map_or(true, |m| m.len() > MAX_SEARCH_BYTES) {
                    continue;
                }
                let Ok(bytes) = std::fs::read(path) else { continue };
                owned = crate::document::decode_text(&bytes);
                &owned
            }
        };
        let mut hits = Vec::new();
        for (line_no, line) in text.lines().enumerate() {
            let mut matches = crate::find::find_all(line, query, case_sensitive);
            if matches.is_empty() {
                continue;
            }
            let remaining = max_hits - result.total;
            if matches.len() >= remaining {
                matches.truncate(remaining);
                result.truncated = true;
            }
            result.total += matches.len();
            hits.extend(hits_for_line(line_no, line, &matches));
            if result.truncated {
                break;
            }
        }
        if !hits.is_empty() {
            result.files.push(FileHits { path: path.clone(), hits });
        }
        if result.truncated {
            break;
        }
    }
    result
}

/// Build `Hit`s for all `matches` on `line`, slicing bounded context windows on very long lines
/// in a single pass so multi-megabyte lines never allocate `matches.len() * line.len()`.
fn hits_for_line(line_no: usize, line: &str, matches: &[std::ops::Range<usize>]) -> Vec<Hit> {
    if line.len() <= MAX_HIT_LINE_BYTES {
        return matches
            .iter()
            .map(|m| Hit { line: line_no, start: m.start, end: m.end, text: line.to_owned(), text_start: 0 })
            .collect();
    }

    let mut order: Vec<usize> = (0..matches.len()).collect();
    if !matches.windows(2).all(|w| w[0].start <= w[1].start) {
        order.sort_by_key(|&i| matches[i].start);
    }
    let windows: Vec<(usize, usize)> = matches
        .iter()
        .map(|m| {
            let ws = m.start.saturating_sub(HIT_CONTEXT_BEFORE);
            let we = m.end.saturating_add(HIT_CONTEXT_AFTER).min(ws.saturating_add(MAX_HIT_CHARS));
            (ws, we.max(m.start.saturating_add(1)))
        })
        .collect();

    let mut out: Vec<Option<(String, usize)>> = vec![None; matches.len()];
    let mut active: Vec<(usize, usize, usize)> = Vec::new();
    let mut next = 0;

    for (char_idx, (byte_idx, _)) in line.char_indices().enumerate() {
        active.retain(|&(idx, we, start_byte)| {
            if char_idx >= we {
                out[idx] = Some((line[start_byte..byte_idx].to_owned(), windows[idx].0));
                false
            } else {
                true
            }
        });
        while next < order.len() {
            let idx = order[next];
            let (ws, we) = windows[idx];
            if char_idx < ws {
                break;
            }
            if ws >= we {
                out[idx] = Some((String::new(), ws));
            } else {
                active.push((idx, we, byte_idx));
            }
            next += 1;
        }
        if next == order.len() && active.is_empty() {
            break;
        }
    }
    for (idx, _, start_byte) in active {
        out[idx] = Some((line[start_byte..].to_owned(), windows[idx].0));
    }

    matches
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let (text, text_start) = out[i].take().unwrap_or_default();
            Hit { line: line_no, start: m.start, end: m.end, text, text_start }
        })
        .collect()
}

/// A short excerpt of `hit`'s line around the match: (before, match, after).
pub fn excerpt(hit: &Hit) -> (String, String, String) {
    let chars: Vec<char> = hit.text.chars().collect();
    let start = hit.start.saturating_sub(hit.text_start).min(chars.len());
    let end = hit.end.saturating_sub(hit.text_start).min(chars.len());
    let from = start.saturating_sub(30);
    // Start at a word boundary when cutting the line.
    let from = if from == 0 { 0 } else { (from..start).find(|&i| chars[i - 1] == ' ').unwrap_or(from) };
    let to = (end + 80).min(chars.len());
    let before: String = chars[from..start].iter().collect();
    let before = if hit.text_start + from > 0 { format!("…{}", before) } else { before.trim_start().to_owned() };
    let after: String = chars[end..to].iter().collect();
    let after = if to < chars.len() { format!("{after}…") } else { after };
    (before, chars[start..end].iter().collect(), after)
}

/// Character position of (`line`, `column`) in `text`.
pub fn char_offset(text: &str, line: usize, column: usize) -> usize {
    let mut offset = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i == line {
            return offset + column.min(l.chars().count());
        }
        offset += l.chars().count() + 1;
    }
    text.chars().count()
}

// ---------------------------------------------------------------------------
// File operations
// ---------------------------------------------------------------------------

/// Check a name typed for a new or renamed file or folder.
pub fn valid_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name".to_owned());
    }
    if name == "." || name == ".." || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("A name can't contain / \\ : * ? \" < > |".to_owned());
    }
    Ok(name)
}

/// The name for a new document: `.md` is added if there is no extension.
pub fn document_name(name: &str) -> String {
    if Path::new(name).extension().is_some() { name.to_owned() } else { format!("{name}.md") }
}

/// `path` after the file or folder `from` was renamed or moved to `to`, if it was inside.
pub fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_folder(files: &[&str]) -> TempDir {
        let root = std::env::temp_dir().join(format!("dotmdpad-ws-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        for f in files {
            let path = root.join(f);
            if f.ends_with('/') {
                std::fs::create_dir_all(&path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, format!("# {f}\n\nHello World\nhello again\n")).unwrap();
            }
        }
        TempDir(root)
    }

    fn names(nodes: &[Node]) -> Vec<String> {
        nodes.iter().map(|n| if n.children.is_some() { format!("{}/", n.name) } else { n.name.clone() }).collect()
    }

    #[test]
    fn scans_documents_and_folders() {
        let dir = temp_folder(&[
            "b.md",
            "A.markdown",
            "notes 10.md",
            "notes 2.md",
            "image.png",
            "docs/guide.md",
            "docs/deep/x.txt",
            "src/main.rs",
            "empty/",
            ".git/config.md",
            "node_modules/pkg/readme.md",
        ]);
        let folder = scan(&dir.0);
        assert_eq!(names(&folder.tree), ["docs/", "empty/", "A.markdown", "b.md", "notes 2.md", "notes 10.md"]);
        let docs = &folder.tree[0].children.as_ref().unwrap();
        assert_eq!(names(docs), ["deep/", "guide.md"]);
        let rel: Vec<String> = folder.files.iter().map(|p| folder.relative(p)).collect();
        assert_eq!(rel, ["A.markdown", "b.md", "docs/deep/x.txt", "docs/guide.md", "notes 10.md", "notes 2.md"]);
        assert!(!folder.truncated);
    }

    #[test]
    fn fuzzy_matching_prefers_file_names() {
        assert!(fuzzy_score("gd", "docs/guide.md").is_some());
        assert!(fuzzy_score("xyz", "docs/guide.md").is_none());
        assert!(fuzzy_score("guide", "guide.md") > fuzzy_score("guide", "g/u/i/d/e.md"));
        assert!(fuzzy_score("read", "readme.md") > fuzzy_score("read", "docs/thread.md"));
        assert!(fuzzy_score("docs guide", "docs/guide.md").is_some());
        assert!(fuzzy_score("guide docs", "docs/guide.md").is_some(), "terms in any order");
        assert!(fuzzy_score("Guide", "docs/guide.md").is_some(), "case-insensitive");
        let candidates: Vec<(String, ())> =
            ["archive/old-meeting-notes.md", "meeting.md", "notes/meetings/2024.md"].iter().map(|s| (s.to_string(), ())).collect();
        let best: Vec<&str> = best_matches("meeting", &candidates, 10).iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(best[0], "meeting.md");
        assert_eq!(best.len(), 3);
        assert_eq!(best_matches("", &candidates, 2).len(), 2);
    }

    #[test]
    fn searches_files_and_open_documents() {
        let dir = temp_folder(&["a.md", "sub/b.md"]);
        let folder = scan(&dir.0);
        let cancel = AtomicBool::new(false);
        let result = search(&folder.files, "hello", false, &HashMap::new(), &cancel, 100);
        assert_eq!(result.total, 4);
        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].hits[0], Hit { line: 2, start: 0, end: 5, text: "Hello World".to_owned(), text_start: 0 });
        let result = search(&folder.files, "hello", true, &HashMap::new(), &cancel, 100);
        assert_eq!(result.total, 2);
        // Unsaved text in an open tab is searched instead of the file.
        let open = HashMap::from([(folder.files[0].clone(), "nothing\nsay hello\n".to_owned())]);
        let result = search(&folder.files, "hello", true, &open, &cancel, 100);
        assert_eq!(result.files[0].hits, [Hit { line: 1, start: 4, end: 9, text: "say hello".to_owned(), text_start: 0 }]);
        let result = search(&folder.files, "l", false, &HashMap::new(), &cancel, 5);
        assert!(result.truncated);
        assert_eq!(result.total, 5);
    }

    #[test]
    fn long_lines_keep_bounded_excerpts() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("huge.md");
        let padding = "word ".repeat(200);
        let line = format!("{padding}needle {padding}needle end");
        std::fs::write(&path, &line).unwrap();
        let cancel = AtomicBool::new(false);
        let result = search(&[path], "needle", true, &HashMap::new(), &cancel, 50);
        assert_eq!(result.total, 2);
        for hit in &result.files[0].hits {
            assert!(hit.text.len() <= MAX_HIT_LINE_BYTES * 4);
            let (before, m, after) = excerpt(hit);
            assert!(before.starts_with('…'), "{before:?}");
            assert_eq!(m, "needle");
            assert!(after.ends_with('…') || after.ends_with("end"), "{after:?}");
        }
    }

    #[test]
    fn excerpts_and_offsets() {
        let hit = Hit { line: 0, start: 4, end: 9, text: "say hello there".to_owned(), text_start: 0 };
        assert_eq!(excerpt(&hit), ("say ".to_owned(), "hello".to_owned(), " there".to_owned()));
        let long = format!("{} needle {}", "word ".repeat(20), "tail ".repeat(30));
        let start = long.find("needle").unwrap();
        let (before, m, after) = excerpt(&Hit { line: 0, start, end: start + 6, text: long.clone(), text_start: 0 });
        assert!(before.starts_with('…') && before.len() < 40, "{before:?}");
        assert_eq!(m, "needle");
        assert!(after.ends_with('…'));
        assert_eq!(char_offset("ab\nçde\nf", 1, 2), 5);
        assert_eq!(char_offset("ab\nçde\nf", 2, 9), 8);
        assert_eq!(char_offset("ab", 5, 0), 2);
    }

    #[test]
    fn names_and_moves() {
        assert_eq!(valid_name("  notes "), Ok("notes"));
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("").is_err());
        assert!(valid_name("..").is_err());
        assert_eq!(document_name("notes"), "notes.md");
        assert_eq!(document_name("notes.txt"), "notes.txt");
        let (from, to) = (Path::new("/r/docs"), Path::new("/r/manuals"));
        assert_eq!(moved_path(Path::new("/r/docs/a.md"), from, to), Some(PathBuf::from("/r/manuals/a.md")));
        assert_eq!(moved_path(Path::new("/r/docs"), from, to), Some(PathBuf::from("/r/manuals")));
        assert_eq!(moved_path(Path::new("/r/docs2/a.md"), from, to), None);
    }
}
