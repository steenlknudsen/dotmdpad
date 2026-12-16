//! Auto-format: turn raw plain text (notes, e-mails, text copied from documents or
//! spreadsheets) into tidy Markdown.
//!
//! The rules are deliberately conservative and never rewrite words: they only add Markdown
//! structure. Text that is already Markdown is left alone, so running the formatter twice
//! gives the same result.
//!
//! * Headings: `Title` / `ALL CAPS` lines on their own, `1.2 Numbered sections`,
//!   and `====`/`----` underlined titles.
//! * Lists: `•`, `●`, `–`, `*`, `+` bullets, `1)` / `(1)` / `a)` numbering, nesting by
//!   indentation, and `[ ]` / `☐` / `☑` / `✓` check items.
//! * Tables: tab-separated rows (pasted from Excel, Sheets…), `|` rows without a header
//!   separator, and columns aligned with spaces.
//! * Code: indented blocks become fenced code blocks.
//! * Links: bare URLs, `www.` addresses and e-mail addresses become clickable.
//! * Small touches: `Note:`/`Warning:` labels, short `Label:` lines before lists, kept line
//!   breaks in addresses/poems, and `----` separator lines.

use std::{borrow::Cow, ops::Range, sync::LazyLock};

use regex::Regex;

/// What the formatter changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub headings: usize,
    pub lists: usize,
    pub tables: usize,
    pub code_blocks: usize,
    pub links: usize,
    pub line_breaks: usize,
    pub other: usize,
}

impl Report {
    pub fn total(&self) -> usize {
        self.headings + self.lists + self.tables + self.code_blocks + self.links + self.line_breaks + self.other
    }

    /// A short human-readable summary, e.g. "2 headings, 1 list, 3 links".
    pub fn summary(&self) -> String {
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let parts: Vec<String> = [
            (self.headings, "heading", "headings"),
            (self.lists, "list", "lists"),
            (self.tables, "table", "tables"),
            (self.code_blocks, "code block", "code blocks"),
            (self.links, "link", "links"),
            (self.line_breaks, "line-break block", "line-break blocks"),
            (self.other, "other fix", "other fixes"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| plural(n, one, many))
        .collect();
        if parts.is_empty() { "nothing to change".to_owned() } else { parts.join(", ") }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Heading,
    List,
    Paragraph,
    Other,
}

/// Does this text already look like Markdown? (Used to skip auto-formatting on paste.)
pub fn looks_like_markdown(text: &str) -> bool {
    static MARKERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^#{1,6} \S|^```|^~~~|\]\([^)]*\)|^\s*\|?\s*:?-{3,}:?\s*\||\*\*\S|^\s*[-*] \[[ xX]\]|^> ")
            .expect("valid regex")
    });
    MARKERS.find_iter(text).take(2).count() >= 2
}

// ---------------------------------------------------------------------------
// Line level helpers
// ---------------------------------------------------------------------------

/// Clean a line: unify odd spaces, drop zero-width characters, trim trailing whitespace
/// (but keep a Markdown hard break of two or more trailing spaces, and trailing tabs,
/// which may be empty spreadsheet cells; [`Formatter::block`] drops them otherwise).
fn clean_line(line: &str) -> String {
    let mut s: String = line
        .chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{FEFF}'))
        .map(|c| if matches!(c, '\u{00A0}' | '\u{2007}' | '\u{202F}') { ' ' } else { c })
        .collect();
    let trimmed_len = s.trim_end().len();
    let trailing = &s[trimmed_len..];
    let hard_break = trailing.len() >= 2 && trailing.chars().all(|c| c == ' ');
    let tabs = trailing.matches('\t').count();
    s.truncate(trimmed_len);
    if !s.is_empty() {
        if hard_break {
            s.push_str("  ");
        }
        s.push_str(&"\t".repeat(tabs));
    }
    s
}

/// Indentation width in columns (tab = 4).
fn indent_width(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Marker {
    Bullet,
    Number(u64),
    Letter(u64),
    Task(bool),
}

#[derive(Debug, Clone)]
struct ItemLine {
    indent: usize,
    marker: Marker,
    text: String,
}

static NUMBER_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\(?(\d{1,3})[.)]\s+(\S.*)$").expect("valid regex"));
static LETTER_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\(?([a-zA-Z])[.)]\s+(\S.*)$").expect("valid regex"));

/// Parse a list item line. Lettered items (`a)`) are only accepted when `letters` is set,
/// because a single "A. Smith" is far more likely to be a name than a list.
fn parse_item(line: &str, letters: bool) -> Option<ItemLine> {
    let indent = indent_width(line);
    let body = line.trim_start();

    let task = |s: &str| -> Option<(bool, String)> {
        for (marker, done) in [
            ("[ ]", false),
            ("[]", false),
            ("[x]", true),
            ("[X]", true),
            ("☐", false),
            ("☑", true),
            ("☒", true),
            ("✓", true),
            ("✔", true),
            ("✅", true),
        ] {
            if let Some(rest) = s.strip_prefix(marker) {
                let rest = rest.trim_start();
                if !rest.is_empty() && (rest.len() < s.len() - marker.len() || !marker.starts_with('[')) {
                    return Some((done, rest.to_owned()));
                }
            }
        }
        None
    };

    // Bullets: ASCII ones need a following space; typographic bullets don't.
    let mut chars = body.chars();
    if let Some(first) = chars.next() {
        let rest = chars.as_str();
        let bullet_rest = match first {
            '-' | '*' | '+' => rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t')),
            '•' | '●' | '▪' | '◦' | '·' | '‣' | '–' | '—' | '■' | '►' | '▶' | '➤' | '➢' | '→' => Some(rest),
            _ => None,
        };
        if let Some(rest) = bullet_rest {
            let rest = rest.trim_start();
            if rest.is_empty() {
                return None;
            }
            if let Some((done, text)) = task(rest) {
                return Some(ItemLine { indent, marker: Marker::Task(done), text });
            }
            return Some(ItemLine { indent, marker: Marker::Bullet, text: rest.to_owned() });
        }
    }
    if let Some((done, text)) = task(body) {
        return Some(ItemLine { indent, marker: Marker::Task(done), text });
    }
    if let Some(c) = NUMBER_ITEM.captures(body) {
        let n = c[1].parse().unwrap_or(1);
        return Some(ItemLine { indent, marker: Marker::Number(n), text: c[2].to_owned() });
    }
    if letters && let Some(c) = LETTER_ITEM.captures(body) {
        let letter = c[1].chars().next().unwrap_or('a').to_ascii_lowercase();
        let n = u64::from(letter as u8 - b'a') + 1;
        return Some(ItemLine { indent, marker: Marker::Letter(n), text: c[2].to_owned() });
    }
    None
}

fn is_rule_line(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.chars().count() >= 3
        && ['-', '_', '*', '=', '~'].iter().any(|&m| t.chars().all(|c| c == m))
}

fn fence_of(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start();
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.chars().take_while(|&x| x == c).count();
    (n >= 3).then_some((c, n))
}

// ---------------------------------------------------------------------------
// Inline: links and e-mail addresses
// ---------------------------------------------------------------------------

static LINKISH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<url>\b(?:https?://|www\.)[^\s<>\[\]]+)|(?P<email>\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b)",
    )
    .expect("valid regex")
});

/// Trim punctuation that is probably not part of a URL (sentence end, closing paren).
fn trim_url(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let s = &url[..end];
        let Some(last) = s.chars().last() else { break };
        let unbalanced_paren = last == ')' && s.matches('(').count() < s.matches(')').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"') || unbalanced_paren {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    &url[..end]
}

fn link_gap(text: &str, report: &mut Report) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut last = 0;
    for caps in LINKISH.captures_iter(text) {
        let whole = caps.get(0).expect("match");
        // Skip matches glued to a preceding '@', '/' or '.' (part of something bigger).
        if whole.start() > 0 && matches!(text.as_bytes()[whole.start() - 1], b'@' | b'/' | b'.') {
            continue;
        }
        if let Some(url) = caps.name("url") {
            let trimmed = trim_url(url.as_str());
            if trimmed.len() <= 7 || trimmed.eq_ignore_ascii_case("https://") || trimmed.eq_ignore_ascii_case("http://") {
                continue;
            }
            out.push_str(&text[last..url.start()]);
            if trimmed.starts_with("www.") {
                if trimmed.matches('(').count() == trimmed.matches(')').count() {
                    out.push_str(&format!("[{trimmed}](https://{trimmed})"));
                } else {
                    out.push_str(&format!("[{trimmed}](<https://{trimmed}>)"));
                }
            } else {
                out.push_str(&format!("<{trimmed}>"));
            }
            last = url.start() + trimmed.len();
            report.links += 1;
        } else if let Some(email) = caps.name("email") {
            if email.start() >= 7 && text.as_bytes()[email.start() - 7..email.start()].eq_ignore_ascii_case(b"mailto:") {
                continue;
            }
            out.push_str(&text[last..email.start()]);
            out.push_str(&format!("<{}>", email.as_str()));
            last = email.end();
            report.links += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

struct InlineDelimiters {
    failed_ticks: u64,
    failed_long_ticks: std::collections::HashSet<usize>,
    link_ends: std::collections::HashMap<usize, usize>,
}

impl InlineDelimiters {
    fn new(bytes: &[u8]) -> Self {
        let mut me = Self {
            failed_ticks: 0,
            failed_long_ticks: std::collections::HashSet::new(),
            link_ends: std::collections::HashMap::new(),
        };
        if !bytes.contains(&b'[') {
            return me;
        }
        // Single linear pass to match `[` -> `]` (skipping backticks & escapes) and `(` -> `)`.
        let mut brackets: Vec<usize> = Vec::new();
        let mut bracket_close: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        let mut parens: Vec<usize> = Vec::new();
        let mut paren_close: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();

        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => i += 2,
                b'\\' => i += 1,
                b'`' => {
                    if let Some(end) = me.skip_backtick(bytes, i) {
                        i = end;
                    } else {
                        i = advance_backticks(bytes, i);
                    }
                }
                b'!' if bytes.get(i + 1) == Some(&b'[') => {
                    brackets.push(i);
                    i += 2;
                }
                b'[' => {
                    brackets.push(i);
                    i += 1;
                }
                b']' => {
                    if let Some(open) = brackets.pop() {
                        bracket_close.insert(open, i);
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }

        // Now match `(` -> `)` in a single pass (skipping backslash escapes).
        let mut j = 0;
        while j < bytes.len() {
            match bytes[j] {
                b'\\' if bytes.get(j + 1).is_some_and(u8::is_ascii_punctuation) => j += 2,
                b'\\' => j += 1,
                b'(' => {
                    parens.push(j);
                    j += 1;
                }
                b')' => {
                    if let Some(open) = parens.pop() {
                        paren_close.insert(open, j + 1);
                    }
                    j += 1;
                }
                _ => j += 1,
            }
        }

        for (open, close_bracket) in bracket_close {
            let paren_start = close_bracket + 1;
            if bytes.get(paren_start) == Some(&b'(')
                && let Some(&end) = paren_close.get(&paren_start)
            {
                me.link_ends.insert(open, end);
            }
        }
        // Reset forward-only backtick miss caches so `inline` can match earlier closed spans
        // before hitting any trailing unclosed backtick run.
        me.failed_ticks = 0;
        me.failed_long_ticks.clear();
        me
    }

    fn skip_backtick(&mut self, bytes: &[u8], start: usize) -> Option<usize> {
        let mut i = start;
        while i < bytes.len() && bytes[i] == b'`' {
            i += 1;
        }
        let ticks = i - start;
        if ticks <= 64 {
            if (self.failed_ticks & (1u64 << (ticks - 1))) != 0 {
                return None;
            }
        } else if self.failed_long_ticks.contains(&ticks) {
            return None;
        }
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let end = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                if i - end == ticks {
                    return Some(i);
                }
            } else {
                i += 1;
            }
        }
        if ticks <= 64 {
            self.failed_ticks |= 1u64 << (ticks - 1);
        } else {
            self.failed_long_ticks.insert(ticks);
        }
        None
    }
}

fn advance_backticks(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] == b'`' {
        i += 1;
    }
    i
}

fn skip_autolink(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start + 1..)?;
    let end = rest.find('>')?;
    let inner = &rest[..end];
    (!inner.is_empty() && !inner.chars().any(char::is_whitespace) && !inner.contains('<'))
        .then_some(start + 1 + end + 1)
}

/// Make bare URLs and e-mail addresses clickable, leaving code and existing links alone.
fn inline(text: &str, report: &mut Report) -> String {
    let bytes = text.as_bytes();
    if !bytes.iter().any(|&b| matches!(b, b'`' | b'[' | b'<')) {
        return link_gap(text, report);
    }
    let mut delims = InlineDelimiters::new(bytes);
    let mut out = String::with_capacity(text.len() + 16);
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let protected_end = match bytes[i] {
            b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => {
                i += 2;
                continue;
            }
            b'`' => {
                if let Some(end) = delims.skip_backtick(bytes, i) {
                    Some(end)
                } else {
                    i = advance_backticks(bytes, i);
                    continue;
                }
            }
            b'!' if bytes.get(i + 1) == Some(&b'[') => delims.link_ends.get(&i).copied(),
            b'[' => delims.link_ends.get(&i).copied(),
            b'<' => skip_autolink(text, i),
            _ => None,
        };
        if let Some(end) = protected_end {
            out.push_str(&link_gap(&text[last..i], report));
            out.push_str(&text[i..end]);
            last = end;
            i = end;
        } else {
            let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }
    out.push_str(&link_gap(&text[last..], report));
    out
}

static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(note|tip|important|warning|caution|nb|n\.b\.|ps|p\.s\.|todo|fyi|update|reminder)\s*:\s*")
        .expect("valid regex")
});

/// `Note: text` -> `**Note:** text`.
fn bold_label(line: &str, report: &mut Report) -> String {
    if let Some(m) = LABEL.find(line) {
        let label = line[..m.end()].trim_end().trim_end_matches(':').trim_end();
        report.other += 1;
        let rest = &line[m.end()..];
        return if rest.is_empty() { format!("**{label}:**") } else { format!("**{label}:** {rest}") };
    }
    line.to_owned()
}

// ---------------------------------------------------------------------------
// Headings
// ---------------------------------------------------------------------------

static NUMBERED_SECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,2}(?:\.\d{1,2})*)\.?\s+\S").expect("valid regex"));

const NOT_HEADINGS: &[&str] = &[
    "hi", "hello", "hey", "dear", "thanks", "thank you", "best", "regards", "kind regards", "best regards",
    "cheers", "sincerely", "yours", "love", "bye", "ok", "okay", "yes", "no",
];

/// If `line` looks like a section title, return its heading level and text.
///
/// `numbered_depth_ok` allows `1.2 Title` style sections; `first` means this is the very
/// first block of a document without a `#` title, which then becomes the `#` title.
fn heading_for(line: &str, first: bool) -> Option<(usize, String)> {
    let t = line.trim();
    let len = t.chars().count();
    if !(2..=70).contains(&len) || t.split_whitespace().count() > 10 || !t.chars().any(char::is_alphabetic) {
        return None;
    }
    let last = t.chars().last()?;
    if matches!(last, '.' | ',' | ';' | '!' | '?' | ':' | '*' | '_' | ')' | '"' | '\'') {
        return None;
    }
    if t.contains("](") || t.starts_with(['#', '>', '<', '|', '[', '`', '!', '*', '_', '-', '+', '(']) {
        return None;
    }
    // "Label: value" lines, links and addresses are content, not titles.
    if t.contains(": ") || t.contains("://") || t.contains('@') || t.contains('<') || t.contains("www.") {
        return None;
    }
    let lower = t.to_lowercase();
    if NOT_HEADINGS.iter().any(|w| lower == *w || lower.starts_with(&format!("{w} ")) || lower.starts_with(&format!("{w},"))) {
        return None;
    }
    let base_level = if first { 1 } else { 2 };

    // "1.2 Scope" -> ### 1.2 Scope
    if let Some(c) = NUMBERED_SECTION.captures(t) {
        let depth = c[1].split('.').count();
        let rest = t[c.get(1).map_or(0, |m| m.end())..].trim_start_matches('.').trim();
        if rest.chars().next().is_some_and(char::is_uppercase) {
            return Some(((depth + 1).min(6), t.to_owned()));
        }
        return None;
    }

    let first_char = t.chars().next()?;
    if !first_char.is_uppercase() {
        return None;
    }
    let letters: Vec<char> = t.chars().filter(|c| c.is_alphabetic()).collect();
    let all_caps = letters.len() >= 3 && letters.iter().all(|c| !c.is_lowercase());
    if all_caps {
        return Some((base_level, t.to_owned()));
    }
    // Title-like: at least half of the longer words are capitalised.
    let long_words: Vec<&str> = t.split_whitespace().filter(|w| w.chars().count() > 3).collect();
    let capitalised = long_words.iter().filter(|w| w.chars().next().is_some_and(char::is_uppercase)).count();
    if long_words.is_empty() || capitalised * 2 >= long_words.len() {
        return Some((base_level, t.to_owned()));
    }
    None
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

static MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s{2,}").expect("valid regex"));

fn escape_cell(cell: &str) -> String {
    cell.trim().replace('|', "\\|")
}

fn is_numeric(cell: &str) -> bool {
    let t = cell.trim().trim_end_matches('%').trim_start_matches(['$', '€', '£', '-', '+']);
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' '))
}

#[derive(Clone, Copy)]
enum TableKind {
    Tabs,
    Pipes,
    Spaces,
}

fn pipe_cells(line: &str) -> std::str::Split<'_, char> {
    let text = line.trim();
    let text = text.strip_prefix('|').unwrap_or(text);
    text.strip_suffix('|').unwrap_or(text).split('|')
}

impl TableKind {
    fn columns(self, line: &str) -> usize {
        match self {
            Self::Tabs => line.split('\t').count(),
            Self::Pipes => {
                let cells = pipe_cells(line);
                let separator = cells.clone().all(|cell| {
                    let cell = cell.trim();
                    let mid = cell.strip_prefix(':').unwrap_or(cell);
                    let mid = mid.strip_suffix(':').unwrap_or(mid);
                    !mid.is_empty() && mid.chars().all(|c| c == '-')
                });
                if separator { 0 } else { cells.count() }
            }
            Self::Spaces => {
                if indent_width(line) >= 4
                    || line.trim_end().ends_with(['.', ';', '{', '}', ')'])
                    || parse_item(line, false).is_some()
                {
                    return 0;
                }
                let columns = MULTI_SPACE.split(line.trim()).count();
                if columns <= 12 { columns } else { 0 }
            }
        }
    }

    fn suffix_start(self, lines: &[String]) -> usize {
        let columns = self.columns(lines.last().expect("nonempty block"));
        if columns < 2 {
            return lines.len();
        }
        lines.iter().rposition(|line| self.columns(line) != columns).map_or(0, |i| i + 1)
    }

    fn rows(self, lines: &[String]) -> Vec<Vec<String>> {
        fn own_cells<'a>(cells: impl Iterator<Item = &'a str>) -> Vec<String> {
            cells.map(|cell| cell.trim().to_owned()).collect()
        }

        let mut rows: Vec<Vec<String>> = lines
            .iter()
            .map(|line| match self {
                Self::Tabs => own_cells(line.split('\t')),
                Self::Pipes => own_cells(pipe_cells(line)),
                Self::Spaces => MULTI_SPACE.split(line.trim()).map(str::to_owned).collect(),
            })
            .collect();
        if matches!(self, Self::Tabs) {
            // A trailing tab on every row is a copy artifact; an empty last cell on some rows is data.
            while rows[0].len() > 2 && rows.iter().all(|row| row.last().is_some_and(String::is_empty)) {
                rows.iter_mut().for_each(|row| {
                    row.pop();
                });
            }
        }
        rows
    }
}

fn render_table(rows: &[Vec<String>], report: &mut Report) -> String {
    let cols = rows[0].len();
    let numeric: Vec<bool> = (0..cols)
        .map(|c| {
            rows[1..].iter().any(|r| is_numeric(&r[c]))
                && rows[1..].iter().all(|r| is_numeric(&r[c]) || r[c].trim().is_empty())
        })
        .collect();
    let mut out = String::new();
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    out.push_str(&line(rows[0].iter().map(|c| escape_cell(&inline(c, report))).collect()));
    out.push('\n');
    out.push_str(&line(numeric.iter().map(|&n| if n { "---:".to_owned() } else { "---".to_owned() }).collect()));
    for row in &rows[1..] {
        out.push('\n');
        out.push_str(&line(row.iter().map(|c| escape_cell(&inline(c, report))).collect()));
    }
    out
}

// ---------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------

/// Format a run of list lines. Unindented lines that start with a capital letter end the
/// list and start a paragraph; other non-item lines continue the previous item.
fn format_list(lines: &[String], letters: bool, report: &mut Report) -> (String, usize) {
    // Stack of (original indent, output content column) for nesting.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut letter_counts: Vec<u64> = Vec::new();
    let mut consumed = 0;
    for line in lines {
        if let Some(item) = parse_item(line, letters) {
            while let Some(&(orig, _)) = stack.last() {
                if item.indent > orig {
                    break;
                }
                stack.pop();
            }
            let depth = stack.len();
            letter_counts.truncate(depth + 1);
            letter_counts.resize(depth + 1, 0);
            let indent = stack.last().map_or(0, |&(_, col)| col);
            let marker = match item.marker {
                Marker::Bullet => "- ".to_owned(),
                Marker::Task(done) => format!("- [{}] ", if done { "x" } else { " " }),
                Marker::Number(n) => format!("{n}. "),
                Marker::Letter(_) => {
                    letter_counts[depth] += 1;
                    format!("{}. ", letter_counts[depth])
                }
            };
            // Nested content starts after "- " / "1. " (not after "- [ ] ").
            let content_col = indent + if matches!(item.marker, Marker::Task(_)) { 2 } else { marker.len() };
            stack.push((item.indent, content_col));
            out.push(format!("{}{marker}{}", " ".repeat(indent), inline(&item.text, report)));
        } else {
            let unindented = indent_width(line) == 0;
            if unindented && line.trim().chars().next().is_some_and(char::is_uppercase) {
                break; // a new paragraph after the list
            }
            let col = stack.last().map_or(0, |&(_, col)| col);
            out.push(format!("{}{}", " ".repeat(col), inline(line.trim(), report)));
        }
        consumed += 1;
    }
    (out.join("\n"), consumed)
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

enum Block {
    Fenced(Vec<String>),
    Lines(Vec<String>),
}

struct BlockSuffixes {
    tabs: Range<usize>,
    pipes: Range<usize>,
    spaces: Range<usize>,
    all_pipes: usize,
    indented: usize,
    loose: usize,
    trailing_tab: Option<usize>,
    second_last_letter: Option<usize>,
}

impl BlockSuffixes {
    fn new(lines: &[String]) -> Self {
        let indented = lines.iter().rposition(|line| indent_width(line) < 4).map_or(0, |i| i + 1);
        let two_rows = lines.len().saturating_sub(1);
        // A table's rows must agree through the end of the block. Find the candidate
        // suffixes once so each list/prose split can check them without rescanning.
        Self {
            tabs: TableKind::Tabs.suffix_start(lines)..two_rows.min(indented),
            pipes: TableKind::Pipes.suffix_start(lines)..two_rows,
            spaces: TableKind::Spaces.suffix_start(lines)..lines.len().saturating_sub(2),
            all_pipes: lines.iter().rposition(|line| !line.contains('|')).map_or(0, |i| i + 1),
            indented,
            loose: lines.iter().rposition(|line| indent_width(line) < 2).map_or(0, |i| i + 1),
            trailing_tab: lines.iter().rposition(|line| line.ends_with('\t')),
            second_last_letter: lines
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, line)| LETTER_ITEM.is_match(line.trim_start()))
                .nth(1)
                .map(|(i, _)| i),
        }
    }

    fn table(&self, start: usize) -> Option<TableKind> {
        if self.tabs.contains(&start) {
            Some(TableKind::Tabs)
        } else if self.pipes.contains(&start) {
            Some(TableKind::Pipes)
        } else if self.spaces.contains(&start) {
            Some(TableKind::Spaces)
        } else {
            None
        }
    }
}

fn split_blocks(lines: &[String]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if let Some((c, n)) = fence_of(line) {
            if !current.is_empty() {
                blocks.push(Block::Lines(std::mem::take(&mut current)));
            }
            let mut fenced = vec![line.clone()];
            i += 1;
            while i < lines.len() {
                fenced.push(lines[i].clone());
                let closes = fence_of(&lines[i]).is_some_and(|(c2, n2)| c2 == c && n2 >= n)
                    && lines[i].trim().trim_start_matches(c).is_empty();
                i += 1;
                if closes {
                    break;
                }
            }
            blocks.push(Block::Fenced(fenced));
            continue;
        }
        if is_blank(line) {
            if !current.is_empty() {
                blocks.push(Block::Lines(std::mem::take(&mut current)));
            }
        } else {
            current.push(line.clone());
        }
        i += 1;
    }
    if !current.is_empty() {
        blocks.push(Block::Lines(current));
    }
    blocks
}

struct Formatter {
    report: Report,
    has_title: bool,
    out: Vec<(Kind, String)>,
}

impl Formatter {
    fn push(&mut self, kind: Kind, text: String) {
        self.out.push((kind, text));
    }

    fn last_kind(&self) -> Option<Kind> {
        self.out.last().map(|(k, _)| *k)
    }

    fn paragraph(&mut self, lines: &[String]) {
        let mut text_lines: Vec<String> = lines.iter().map(|l| inline(l.trim_start(), &mut self.report)).collect();
        if let Some(first) = text_lines.first_mut() {
            *first = bold_label(first, &mut self.report);
        }
        // Short lines (addresses, signatures, poems): keep the line breaks.
        let short = lines.len() >= 2 && lines.iter().all(|l| l.trim().chars().count() <= 45);
        if short && !lines[..lines.len() - 1].iter().all(|l| l.ends_with("  ") || l.ends_with('\\')) {
            let n = text_lines.len();
            for l in &mut text_lines[..n - 1] {
                if !l.ends_with("  ") && !l.ends_with('\\') {
                    l.push_str("  ");
                }
            }
            self.report.line_breaks += 1;
        }
        self.push(Kind::Paragraph, text_lines.join("\n"));
    }

    fn block(&mut self, lines: &[String], mut index: usize, next: Option<&Block>) {
        let mut lines = Cow::Borrowed(lines);
        let mut suffixes = BlockSuffixes::new(&lines);
        let mut start = 0;
        while start < lines.len() {
            // Trailing tabs only matter as empty table cells.
            if suffixes.trailing_tab.is_some_and(|last| last >= start)
                && suffixes.table(start).is_none()
                && suffixes.table(start + 1).is_none()
            {
                lines = Cow::Owned(lines[start..].iter().map(|l| l.trim_end().to_owned()).collect());
                suffixes = BlockSuffixes::new(&lines);
                start = 0;
            }

            while let Some(line) = lines.get(start)
                && indent_width(line) < 4
                && line.trim_start().starts_with('#')
                && line.trim_start().trim_start_matches('#').starts_with(' ')
            {
                let heading = inline(line, &mut self.report);
                self.push(Kind::Heading, heading);
                start += 1;
            }
            if start == lines.len() {
                break;
            }
            start += self.block_prefix(&lines[start..], index, next, &suffixes, start);
            index += 1;
        }
    }

    fn block_prefix(
        &mut self,
        lines: &[String],
        index: usize,
        next: Option<&Block>,
        suffixes: &BlockSuffixes,
        start: usize,
    ) -> usize {
        let first_trim = lines[0].trim_start();
        let unindented = indent_width(&lines[0]) < 4;
        let table_kind = suffixes.table(start);

        // Already Markdown: quotes, HTML, pipe tables with a separator row.
        if unindented && first_trim.starts_with('>') {
            let quoted = lines.iter().map(|l| inline(l, &mut self.report)).collect::<Vec<_>>().join("\n");
            self.push(Kind::Other, quoted);
            return lines.len();
        }
        if (unindented && first_trim.starts_with('<'))
            || (lines.len() >= 2 && start >= suffixes.all_pipes && table_kind.is_none())
        {
            self.push(Kind::Other, lines.join("\n"));
            return lines.len();
        }

        // Separator lines.
        if lines.len() == 1 && is_rule_line(&lines[0]) {
            if lines[0].trim() != "---" {
                self.report.other += 1;
            }
            self.push(Kind::Other, "---".to_owned());
            return lines.len();
        }

        // Underlined (setext) titles.
        if lines.len() == 2 && is_rule_line(&lines[1]) && !is_rule_line(&lines[0]) {
            let level = if lines[1].trim().starts_with('=') { 1 } else { 2 };
            let underline = lines[1].trim().chars().next().unwrap_or('-');
            if underline == '=' || underline == '-' {
                self.report.headings += 1;
                self.has_title |= level == 1;
                let text = inline(lines[0].trim(), &mut self.report);
                self.push(Kind::Heading, format!("{} {text}", "#".repeat(level)));
                return lines.len();
            }
        }

        // Tables.
        if let Some(kind) = table_kind {
            self.report.tables += 1;
            let table = render_table(&kind.rows(lines), &mut self.report);
            self.push(Kind::Other, table);
            return lines.len();
        }
        // A title or intro line directly above a table: "Numbers\nRegion\tRevenue\n…".
        if suffixes.table(start + 1).is_some() {
            match heading_for(&lines[0], index == 0 && !self.has_title) {
                Some((level, text)) => {
                    self.report.headings += 1;
                    self.has_title |= level == 1;
                    let text = inline(&text, &mut self.report);
                    self.push(Kind::Heading, format!("{} {text}", "#".repeat(level)));
                }
                None => self.paragraph(&lines[..1]),
            }
            return 1;
        }

        let letters = suffixes.second_last_letter.is_some_and(|last| last >= start);
        // Indented blocks right after a list belong to its last item (a "loose" list):
        // keep them indented so they stay inside the list.
        if self.last_kind() == Some(Kind::List) && start >= suffixes.loose {
            let text = if lines.iter().any(|l| parse_item(l, letters).is_some()) {
                let pad = " ".repeat(lines.iter().map(|l| indent_width(l)).min().unwrap_or(2));
                let (list, _) = format_list(lines, letters, &mut self.report);
                list.lines().map(|l| format!("{pad}{l}")).collect::<Vec<_>>().join("\n")
            } else {
                lines.iter().map(|l| inline(l, &mut self.report)).collect::<Vec<_>>().join("\n")
            };
            if !text.split('\n').eq(lines.iter().map(String::as_str)) {
                self.report.lists += 1;
            }
            self.push(Kind::List, text);
            return lines.len();
        }

        // Indented code (but not the continuation of a list).
        if start >= suffixes.indented
            && self.last_kind() != Some(Kind::List)
            && !lines.iter().any(|l| parse_item(l, false).is_some())
        {
            let strip = lines.iter().map(|l| indent_width(l)).min().unwrap_or(0);
            let body: Vec<String> = lines
                .iter()
                .map(|l| {
                    let mut col = 0;
                    let mut idx = 0;
                    for (i, c) in l.char_indices() {
                        if col >= strip || !(c == ' ' || c == '\t') {
                            idx = i;
                            break;
                        }
                        col += if c == '\t' { 4 } else { 1 };
                        idx = i + c.len_utf8();
                    }
                    l[idx..].to_owned()
                })
                .collect();
            self.report.code_blocks += 1;
            self.push(Kind::Other, format!("```\n{}\n```", body.join("\n")));
            return lines.len();
        }

        // Single-line titles (a heading needs something after it).
        let next_is_list_continuation = |n: u64| {
            matches!(next, Some(Block::Lines(l)) if parse_item(&l[0], false).is_some_and(|i| i.marker == Marker::Number(n + 1)))
        };
        if lines.len() == 1 && next.is_some() {
            let item = parse_item(&lines[0], false);
            let numbered_loose_list = item.as_ref().is_some_and(|i| match i.marker {
                Marker::Number(n) => self.last_kind() == Some(Kind::List) || next_is_list_continuation(n),
                _ => true, // bullets / tasks are never headings
            });
            if !numbered_loose_list
                && let Some((level, text)) = heading_for(&lines[0], index == 0 && !self.has_title)
            {
                self.report.headings += 1;
                self.has_title |= level == 1;
                let text = inline(&text, &mut self.report);
                self.push(Kind::Heading, format!("{} {text}", "#".repeat(level)));
                return lines.len();
            }
        }

        // Lists (possibly introduced by a paragraph or label line).
        if let Some(first_item) = lines.iter().position(|l| parse_item(l, letters).is_some()) {
            // A lone "1. Something" line is handled as a list only if it's followed by more items.
            let intro = &lines[..first_item];
            if !intro.is_empty() {
                let title = (intro.len() == 1).then(|| heading_for(&intro[0], index == 0 && !self.has_title)).flatten();
                if let Some((level, text)) = title {
                    // "ATTENDEES" right above a list is a section title.
                    self.report.headings += 1;
                    self.has_title |= level == 1;
                    let text = inline(&text, &mut self.report);
                    self.push(Kind::Heading, format!("{} {text}", "#".repeat(level)));
                } else if intro.len() == 1 && intro[0].trim().ends_with(':') && intro[0].trim().chars().count() <= 40 {
                    let label = intro[0].trim();
                    if label.starts_with("**") {
                        self.push(Kind::Paragraph, label.to_owned());
                    } else {
                        self.report.other += 1;
                        self.push(Kind::Paragraph, format!("**{label}**"));
                    }
                } else {
                    self.paragraph(intro);
                }
            }
            let rest = &lines[first_item..];
            let (list, consumed) = format_list(rest, letters, &mut self.report);
            if list != rest[..consumed].join("\n") || !intro.is_empty() {
                self.report.lists += 1;
            }
            self.push(Kind::List, list);
            return first_item + consumed;
        }

        // A title line directly followed by its paragraph.
        if lines.len() >= 2
            && let Some((level, text)) = heading_for(&lines[0], index == 0 && !self.has_title)
        {
            // The rest must read like prose (not an address or a signature).
            let second = lines[1].trim();
            let first_len = lines[0].trim().chars().count();
            let ends_sentence = lines[lines.len() - 1].trim_end().ends_with(['.', '!', '?', ':']);
            if second.chars().next().is_some_and(char::is_uppercase)
                && (second.chars().count() >= 40
                    || (ends_sentence && second.split_whitespace().count() >= 3 && first_len * 3 < second.chars().count() * 2))
            {
                self.report.headings += 1;
                self.has_title |= level == 1;
                let text = inline(&text, &mut self.report);
                self.push(Kind::Heading, format!("{} {text}", "#".repeat(level)));
                self.paragraph(&lines[1..]);
                return lines.len();
            }
        }

        self.paragraph(lines);
        lines.len()
    }
}

/// Does `text` end inside an unclosed fenced code block? A fence is only closed by the
/// same character repeated at least as often, so ```` ```` ```` can contain ```` ``` ````.
pub fn ends_inside_fence(text: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        match (open, fence_of(line)) {
            (None, Some(fence)) => open = Some(fence),
            (Some((c, n)), Some((c2, n2))) if c == c2 && n2 >= n && line.trim().trim_start_matches(c).is_empty() => {
                open = None;
            }
            _ => {}
        }
    }
    open.is_some()
}

/// Decide whether text being pasted should be auto-formatted, and format it.
///
/// Only multi-line plain text is formatted: single lines, text that already looks like
/// Markdown, and anything pasted inside a fenced code block are left exactly as they are.
/// `before_cursor` is the document text before the paste position.
pub fn format_paste(before_cursor: &str, pasted: &str) -> Option<(String, Report)> {
    if ends_inside_fence(before_cursor) || !pasted.trim().contains('\n') || looks_like_markdown(pasted) {
        return None;
    }
    // Only text pasted at the very top of a document may get a "# Title".
    let (formatted, report) = autoformat_part(pasted, before_cursor.trim().is_empty());
    let unchanged = formatted == pasted.replace("\r\n", "\n");
    (!unchanged && report.total() > 0).then_some((formatted, report))
}

/// Auto-format a whole document as Markdown. Returns the new text and what was changed.
#[cfg(test)]
pub fn autoformat(input: &str) -> (String, Report) {
    autoformat_part(input, true)
}

/// Auto-format `input` as Markdown. `may_have_title` says whether the first title-like line
/// may become the document's `# Title`; it should be false for text in the middle of a
/// document, so its titles become `##` sections instead.
pub fn autoformat_part(input: &str, may_have_title: bool) -> (String, Report) {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let trailing_newline = normalized.ends_with('\n');
    let body = if trailing_newline { &normalized[..normalized.len() - 1] } else { &normalized };
    let raw_lines: Vec<String> = body.split('\n').map(str::to_owned).collect();
    let mut blocks = split_blocks(&raw_lines);
    for block in &mut blocks {
        if let Block::Lines(lines) = block {
            for line in lines {
                *line = clean_line(line);
            }
        }
    }
    let has_title = !may_have_title
        || blocks
            .iter()
            .any(|b| matches!(b, Block::Lines(lines) if lines.iter().any(|l| l.starts_with("# "))));

    let mut f = Formatter { report: Report::default(), has_title, out: Vec::new() };
    for (i, block) in blocks.iter().enumerate() {
        match block {
            Block::Fenced(lines) => f.push(Kind::Other, lines.join("\n")),
            Block::Lines(lines) => f.block(lines, i, blocks.get(i + 1)),
        }
    }

    let mut out = f.out.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n\n");
    let leading_ws = &normalized[..normalized.len() - normalized.trim_start_matches('\n').len()];
    if trailing_newline && !out.is_empty() {
        out.push('\n');
    }
    if !leading_ws.is_empty() && !out.is_empty() {
        // Keep a leading newline so pasted text still starts on its own line.
        out.insert(0, '\n');
    }
    (out, f.report)
}

#[cfg(test)]
mod tests;
