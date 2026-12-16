//! Pure text-editing helpers used by the formatting toolbar and keyboard shortcuts.
//!
//! All public positions are **character** indices, because that is what egui's
//! text cursor uses. Internally we convert to byte offsets to slice the `String`.

use std::ops::Range;

/// Convert a character index to a byte offset (clamped to the end of the text).
pub fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte, _)| byte)
}

/// Convert a byte offset (must be on a char boundary) to a character index.
pub fn byte_to_char(text: &str, byte_idx: usize) -> usize {
    text[..byte_idx].chars().count()
}

fn sel_to_bytes(text: &str, sel: &Range<usize>) -> Range<usize> {
    let (a, b) = if sel.start <= sel.end {
        (sel.start, sel.end)
    } else {
        (sel.end, sel.start)
    };
    char_to_byte(text, a)..char_to_byte(text, b)
}

fn bytes_to_sel(text: &str, r: Range<usize>) -> Range<usize> {
    let start = byte_to_char(text, r.start);
    start..start + text[r].chars().count()
}

/// Byte offset of the start of the line containing `byte`.
fn line_start(text: &str, byte: usize) -> usize {
    text[..byte].rfind('\n').map_or(0, |i| i + 1)
}

/// Byte offset of the end of the line containing `byte` (position of the `\n`, or text end).
fn line_end(text: &str, byte: usize) -> usize {
    text[byte..].find('\n').map_or(text.len(), |i| byte + i)
}

// ---------------------------------------------------------------------------
// Inline wrapping (bold, italic, strikethrough, inline code)
// ---------------------------------------------------------------------------

/// Toggle an inline marker such as `**`, `*`, `~~` or `` ` `` around the selection.
///
/// * Empty selection: inserts `marker + placeholder + marker` and selects the placeholder.
/// * Selection already wrapped (inside or just outside the selection): removes the markers.
/// * Otherwise: wraps the selection (leading/trailing whitespace is kept outside).
pub fn toggle_wrap(text: &mut String, sel: Range<usize>, marker: &str, placeholder: &str) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let m = marker.len();
    let marker_char = marker.chars().next().unwrap_or('*');

    let removable = |before_run: usize, after_run: usize| -> bool {
        if marker == "*" {
            // `*x*` and `***x***` contain italics, `**x**` does not.
            before_run % 2 == 1 && after_run % 2 == 1
        } else if marker == "`" {
            before_run == m && after_run == m
        } else {
            before_run >= m && after_run >= m
        }
    };

    // Case 1: the selection itself includes the markers, e.g. "**bold**".
    let selected = &text[r.clone()];
    if selected.len() >= 2 * m && !selected.chars().all(|c| c == marker_char) {
        let lead = selected.chars().take_while(|&c| c == marker_char).count();
        let trail = selected.chars().rev().take_while(|&c| c == marker_char).count();
        if removable(lead, trail) {
            let inner = &selected[m..selected.len() - m];
            if !inner.contains(marker) {
                let inner = inner.to_owned();
                text.replace_range(r.clone(), &inner);
                return bytes_to_sel(text, r.start..r.start + inner.len());
            }
        }
    }

    // Case 2: the markers sit just outside the selection.
    let before_run = text[..r.start].chars().rev().take_while(|&c| c == marker_char).count();
    let after_run = text[r.end..].chars().take_while(|&c| c == marker_char).count();
    if r.start >= m && removable(before_run, after_run) && !selected.contains(marker) {
        text.replace_range(r.end..r.end + m, "");
        text.replace_range(r.start - m..r.start, "");
        return bytes_to_sel(text, r.start - m..r.end - m);
    }

    // Case 3: nothing selected -> insert a placeholder.
    if r.is_empty() {
        let insert = format!("{marker}{placeholder}{marker}");
        text.insert_str(r.start, &insert);
        return bytes_to_sel(text, r.start + m..r.start + m + placeholder.len());
    }

    // Case 4: wrap, keeping surrounding whitespace outside the markers.
    let selected = &text[r.clone()];
    let trimmed_start = r.start + (selected.len() - selected.trim_start().len());
    let trimmed_end = r.end - (selected.len() - selected.trim_end().len());
    if trimmed_start >= trimmed_end {
        // Only whitespace selected: behave like an empty selection at the end.
        let insert = format!("{marker}{placeholder}{marker}");
        text.insert_str(r.end, &insert);
        return bytes_to_sel(text, r.end + m..r.end + m + placeholder.len());
    }
    text.insert_str(trimmed_end, marker);
    text.insert_str(trimmed_start, marker);
    bytes_to_sel(text, trimmed_start + m..trimmed_end + m)
}

// ---------------------------------------------------------------------------
// Line based operations (headings, lists, quotes)
// ---------------------------------------------------------------------------

/// The list/quote marker found at the start of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineMarker {
    None,
    Bullet(char),
    Numbered { number: u64, delimiter: char },
    Task { bullet: char, checked: bool },
    Quote,
}

/// A line split into `indent`, `marker` text and the remaining content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLine<'a> {
    pub indent: &'a str,
    pub marker: LineMarker,
    /// The literal marker text including its trailing space, e.g. `"- [ ] "`.
    pub marker_text: &'a str,
    pub rest: &'a str,
}

pub fn parse_line(line: &str) -> ParsedLine<'_> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, body) = line.split_at(indent_len);

    let plain = |rest| ParsedLine { indent, marker: LineMarker::None, marker_text: "", rest };

    // Blockquote
    if let Some(after) = body.strip_prefix('>') {
        let len = if after.starts_with(' ') { 2 } else { 1 };
        return ParsedLine { indent, marker: LineMarker::Quote, marker_text: &body[..len], rest: &body[len..] };
    }

    // Bullet / task
    let mut chars = body.chars();
    if let Some(b @ ('-' | '*' | '+')) = chars.next() {
        let after = &body[1..];
        if after.is_empty() {
            return ParsedLine { indent, marker: LineMarker::Bullet(b), marker_text: body, rest: "" };
        }
        if let Some(after) = after.strip_prefix(' ') {
            for (pattern, checked) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
                if let Some(rest) = after.strip_prefix(pattern)
                    && (rest.is_empty() || rest.starts_with(' '))
                {
                    let len = 2 + pattern.len() + usize::from(rest.starts_with(' '));
                    return ParsedLine {
                        indent,
                        marker: LineMarker::Task { bullet: b, checked },
                        marker_text: &body[..len],
                        rest: &body[len..],
                    };
                }
            }
            return ParsedLine { indent, marker: LineMarker::Bullet(b), marker_text: &body[..2], rest: &body[2..] };
        }
        return plain(body);
    }

    // Numbered
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &body[digits..];
        if let Some(delimiter @ ('.' | ')')) = after.chars().next() {
            let after_delim = &after[1..];
            if after_delim.is_empty() || after_delim.starts_with(' ') {
                let number = body[..digits].parse().unwrap_or(1);
                let len = digits + 1 + usize::from(after_delim.starts_with(' '));
                return ParsedLine {
                    indent,
                    marker: LineMarker::Numbered { number, delimiter },
                    marker_text: &body[..len],
                    rest: &body[len..],
                };
            }
        }
    }

    plain(body)
}

/// Apply `f` to every line touched by the selection and map the selection onto the result.
///
/// `f` receives `(index_within_block, line)` and returns the replacement line.
fn transform_lines(text: &mut String, sel: Range<usize>, mut f: impl FnMut(usize, &str) -> String) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    // A selection ending right at the start of a line does not include that line.
    let effective_end = if r.end > r.start && r.end > 0 && text.as_bytes()[r.end - 1] == b'\n' {
        r.end - 1
    } else {
        r.end
    };
    let block_start = line_start(text, r.start);
    let block_end = line_end(text, effective_end.max(r.start));

    let old_lines: Vec<&str> = text[block_start..block_end].split('\n').collect();
    let new_lines: Vec<String> = old_lines.iter().enumerate().map(|(i, l)| f(i, l)).collect();

    // Map a byte position inside the old block to the new block, assuming edits happen at line starts.
    let map_pos = |pos: usize| -> usize {
        let mut old_offset = block_start;
        let mut new_offset = block_start;
        for (old, new) in old_lines.iter().zip(&new_lines) {
            let old_line_end = old_offset + old.len();
            if pos <= old_line_end {
                let in_line = (pos - old_offset) as isize + new.len() as isize - old.len() as isize;
                let in_line = in_line.clamp(0, new.len() as isize) as usize;
                // Keep on a char boundary of the new line.
                let mut in_line = in_line;
                while !new.is_char_boundary(in_line) {
                    in_line -= 1;
                }
                return new_offset + in_line;
            }
            old_offset = old_line_end + 1;
            new_offset += new.len() + 1;
        }
        new_offset.saturating_sub(1)
    };

    let new_start = map_pos(r.start);
    let new_end = map_pos(r.end.min(block_end).max(r.start));
    let new_end = if r.end > block_end { new_end + (r.end - block_end) } else { new_end };

    let replacement = new_lines.join("\n");
    text.replace_range(block_start..block_end, &replacement);
    let new_end = new_end.min(text.len());
    bytes_to_sel(text, new_start..new_end.max(new_start))
}

/// Set the heading level (1–6) on the selected lines; toggles it off if already at that level.
pub fn set_heading(text: &mut String, sel: Range<usize>, level: usize) -> Range<usize> {
    let level = level.clamp(1, 6);
    let heading_level = |line: &str| -> usize {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        let after = &trimmed[hashes..];
        if (1..=6).contains(&hashes) && (after.is_empty() || after.starts_with(' ')) { hashes } else { 0 }
    };
    let strip = |line: &str| -> String {
        if heading_level(line) > 0 {
            line.trim_start().trim_start_matches('#').trim_start().to_owned()
        } else {
            line.to_owned()
        }
    };

    let r = sel_to_bytes(text, &sel);
    let first = &text[line_start(text, r.start)..line_end(text, r.start)];
    let remove = heading_level(first) == level;
    let prefix = format!("{} ", "#".repeat(level));

    transform_lines(text, sel, |_, line| {
        if remove {
            strip(line)
        } else if line.trim().is_empty() && heading_level(line) == 0 {
            format!("{prefix}{line}")
        } else {
            format!("{prefix}{}", strip(line))
        }
    })
}

/// Which kind of line prefix to toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Bullet,
    Numbered,
    Task,
    Quote,
}

impl LineKind {
    fn matches(self, marker: &LineMarker) -> bool {
        matches!(
            (self, marker),
            (Self::Bullet, LineMarker::Bullet(_))
                | (Self::Numbered, LineMarker::Numbered { .. })
                | (Self::Task, LineMarker::Task { .. })
                | (Self::Quote, LineMarker::Quote)
        )
    }
}

/// Toggle a list or quote prefix on all selected lines.
///
/// If every non-blank line already has the prefix it is removed, otherwise it is added
/// (replacing any other list marker the line had).
pub fn toggle_line_kind(text: &mut String, sel: Range<usize>, kind: LineKind) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let effective_end = if r.end > r.start && text.as_bytes()[r.end - 1] == b'\n' { r.end - 1 } else { r.end };
    let block = &text[line_start(text, r.start)..line_end(text, effective_end.max(r.start))];
    let lines: Vec<&str> = block.split('\n').collect();
    let single = lines.len() == 1;
    let all_have = lines
        .iter()
        .filter(|l| single || !l.trim().is_empty())
        .all(|l| kind.matches(&parse_line(l).marker));

    let mut number = 0u64;
    transform_lines(text, sel, |_, line| {
        let parsed = parse_line(line);
        if all_have {
            return format!("{}{}", parsed.indent, parsed.rest);
        }
        if !single && line.trim().is_empty() {
            return line.to_owned();
        }
        // Quotes wrap whatever is there; lists replace other list markers.
        let (indent, rest) = if kind == LineKind::Quote || parsed.marker == LineMarker::Quote {
            ("", line)
        } else {
            (parsed.indent, parsed.rest)
        };
        let marker = match kind {
            LineKind::Bullet => "- ".to_owned(),
            LineKind::Task => "- [ ] ".to_owned(),
            LineKind::Quote => "> ".to_owned(),
            LineKind::Numbered => {
                number += 1;
                format!("{number}. ")
            }
        };
        format!("{indent}{marker}{rest}")
    })
}

// ---------------------------------------------------------------------------
// Smart Enter: continue lists
// ---------------------------------------------------------------------------

/// Handle Enter at `cursor` (char index) inside a list item or blockquote.
///
/// Returns the new cursor position if the text was changed, or `None` if a plain newline
/// should be inserted instead.
pub fn continue_list(text: &mut String, cursor: usize) -> Option<usize> {
    let pos = char_to_byte(text, cursor);
    let ls = line_start(text, pos);
    let le = line_end(text, pos);
    let line = &text[ls..le];
    let parsed = parse_line(line);
    if parsed.marker == LineMarker::None {
        return None;
    }
    let marker_end = ls + parsed.indent.len() + parsed.marker_text.len();
    if pos < marker_end {
        return None;
    }

    // Empty item -> end the list by clearing the marker.
    if parsed.rest.trim().is_empty() {
        text.replace_range(ls..le, "");
        return Some(byte_to_char(text, ls));
    }

    let next_marker = match parsed.marker {
        LineMarker::None => unreachable!(),
        LineMarker::Bullet(b) => format!("{b} "),
        LineMarker::Task { bullet, .. } => format!("{bullet} [ ] "),
        LineMarker::Numbered { number, delimiter } => format!("{}{delimiter} ", number + 1),
        LineMarker::Quote => "> ".to_owned(),
    };
    let insert = format!("\n{}{next_marker}", parsed.indent);
    text.insert_str(pos, &insert);
    Some(byte_to_char(text, pos + insert.len()))
}

// ---------------------------------------------------------------------------
// Links, images and blocks
// ---------------------------------------------------------------------------

/// Insert a link. The selected text becomes the link text and the URL gets selected.
pub fn insert_link(text: &mut String, sel: Range<usize>) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let selected = text[r.clone()].to_owned();
    if selected.is_empty() {
        let insert = "[link text](https://)";
        text.replace_range(r.clone(), insert);
        return bytes_to_sel(text, r.start + 1..r.start + 10);
    }
    if selected.starts_with("http://") || selected.starts_with("https://") {
        let insert = format!("[link text]({selected})");
        text.replace_range(r.clone(), &insert);
        return bytes_to_sel(text, r.start + 1..r.start + 10);
    }
    let insert = format!("[{selected}](https://)");
    text.replace_range(r.clone(), &insert);
    let url_start = r.start + selected.len() + 3;
    bytes_to_sel(text, url_start..url_start + "https://".len())
}

/// Insert an image reference, selecting the path so it can be typed over.
pub fn insert_image(text: &mut String, sel: Range<usize>) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let alt = if r.is_empty() { "image".to_owned() } else { text[r.clone()].to_owned() };
    let insert = format!("![{alt}](image.png)");
    text.replace_range(r.clone(), &insert);
    let path_start = r.start + alt.len() + 4;
    bytes_to_sel(text, path_start..path_start + "image.png".len())
}

/// Insert a block (table, rule, …) on its own lines, separated by blank lines.
/// `select` is a byte range *within `block`* that should be selected afterwards.
pub fn insert_block(text: &mut String, sel: Range<usize>, block: &str, select: Range<usize>) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let before_text = &text[..r.start];
    let prefix = if before_text.is_empty() || before_text.ends_with("\n\n") {
        ""
    } else if before_text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let after_text = &text[r.end..];
    let suffix = if after_text.is_empty() || after_text.starts_with("\n\n") {
        ""
    } else if after_text.starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let insert = format!("{prefix}{block}{suffix}");
    text.replace_range(r.clone(), &insert);
    let base = r.start + prefix.len();
    bytes_to_sel(text, base + select.start..base + select.end)
}

pub const TABLE_TEMPLATE: &str =
    "| Column 1 | Column 2 | Column 3 |\n| -------- | -------- | -------- |\n| Cell     | Cell     | Cell     |";

pub fn insert_table(text: &mut String, sel: Range<usize>) -> Range<usize> {
    insert_block(text, sel, TABLE_TEMPLATE, 2..10)
}

pub fn insert_rule(text: &mut String, sel: Range<usize>) -> Range<usize> {
    let r = insert_block(text, sel, "---", 3..3);
    // Put the cursor after the rule.
    r.end..r.end
}

/// Wrap the selection in a fenced code block (or insert an empty one).
pub fn insert_code_block(text: &mut String, sel: Range<usize>) -> Range<usize> {
    let r = sel_to_bytes(text, &sel);
    let selected = text[r.clone()].trim_end_matches('\n').to_owned();
    let body = if selected.is_empty() { "code".to_owned() } else { selected };
    let longest = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let block = format!("{fence}\n{body}\n{fence}");
    let start = fence.len() + 1;
    let select = start..start + body.len();
    insert_block(text, sel, &block, select)
}

/// Line (1-based) and column (1-based, in characters) of a character index.
pub fn line_col(text: &str, char_idx: usize) -> (usize, usize) {
    let byte = char_to_byte(text, char_idx);
    let before = &text[..byte];
    let line = before.matches('\n').count() + 1;
    let col = before[line_start(text, byte)..].chars().count() + 1;
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(input: &str, sel: Range<usize>, f: impl FnOnce(&mut String, Range<usize>) -> Range<usize>) -> (String, String) {
        let mut text = input.to_owned();
        let new_sel = f(&mut text, sel);
        let selected: String = text.chars().skip(new_sel.start).take(new_sel.end - new_sel.start).collect();
        (text, selected)
    }

    #[test]
    fn bold_wraps_selection() {
        let (t, s) = apply("hello world", 6..11, |t, s| toggle_wrap(t, s, "**", "bold"));
        assert_eq!(t, "hello **world**");
        assert_eq!(s, "world");
    }

    #[test]
    fn bold_toggles_off_outside_and_inside() {
        let (t, s) = apply("hello **world**", 8..13, |t, s| toggle_wrap(t, s, "**", "bold"));
        assert_eq!(t, "hello world");
        assert_eq!(s, "world");
        let (t, s) = apply("hello **world**", 6..15, |t, s| toggle_wrap(t, s, "**", "bold"));
        assert_eq!(t, "hello world");
        assert_eq!(s, "world");
    }

    #[test]
    fn bold_inserts_placeholder() {
        let (t, s) = apply("ab", 1..1, |t, s| toggle_wrap(t, s, "**", "bold text"));
        assert_eq!(t, "a**bold text**b");
        assert_eq!(s, "bold text");
    }

    #[test]
    fn wrap_keeps_whitespace_outside() {
        let (t, s) = apply("say hi there", 3..7, |t, s| toggle_wrap(t, s, "*", "x"));
        assert_eq!(t, "say *hi* there");
        assert_eq!(s, "hi");
    }

    #[test]
    fn italic_inside_bold_nests() {
        let (t, _) = apply("**bold**", 2..6, |t, s| toggle_wrap(t, s, "*", "x"));
        assert_eq!(t, "***bold***");
        let (t, _) = apply("***bold***", 3..7, |t, s| toggle_wrap(t, s, "*", "x"));
        assert_eq!(t, "**bold**");
        let (t, _) = apply("***bold***", 3..7, |t, s| toggle_wrap(t, s, "**", "x"));
        assert_eq!(t, "*bold*");
    }

    #[test]
    fn wrap_handles_unicode() {
        let (t, s) = apply("æøå ünï", 4..7, |t, s| toggle_wrap(t, s, "~~", "x"));
        assert_eq!(t, "æøå ~~ünï~~");
        assert_eq!(s, "ünï");
    }

    #[test]
    fn heading_set_change_and_toggle() {
        let (t, _) = apply("Title", 2..2, |t, s| set_heading(t, s, 1));
        assert_eq!(t, "# Title");
        let (t, _) = apply("# Title", 3..3, |t, s| set_heading(t, s, 2));
        assert_eq!(t, "## Title");
        let (t, _) = apply("## Title", 3..3, |t, s| set_heading(t, s, 2));
        assert_eq!(t, "Title");
    }

    #[test]
    fn heading_keeps_cursor_in_place() {
        let mut text = "a\nTitle\nb".to_owned();
        let sel = set_heading(&mut text, 4..4, 2); // cursor between "Ti" and "tle"
        assert_eq!(text, "a\n## Title\nb");
        assert_eq!(sel, 7..7);
    }

    #[test]
    fn bullets_toggle_on_and_off() {
        let (t, _) = apply("one\ntwo\n\nthree", 0..14, |t, s| toggle_line_kind(t, s, LineKind::Bullet));
        assert_eq!(t, "- one\n- two\n\n- three");
        let (t, _) = apply(&t, 0..20, |t, s| toggle_line_kind(t, s, LineKind::Bullet));
        assert_eq!(t, "one\ntwo\n\nthree");
    }

    #[test]
    fn numbered_list_replaces_bullets() {
        let (t, _) = apply("- a\n- b", 0..7, |t, s| toggle_line_kind(t, s, LineKind::Numbered));
        assert_eq!(t, "1. a\n2. b");
    }

    #[test]
    fn task_and_quote() {
        let (t, _) = apply("todo", 0..0, |t, s| toggle_line_kind(t, s, LineKind::Task));
        assert_eq!(t, "- [ ] todo");
        let (t, _) = apply("- [x] done", 0..0, |t, s| toggle_line_kind(t, s, LineKind::Task));
        assert_eq!(t, "done");
        let (t, _) = apply("text", 0..0, |t, s| toggle_line_kind(t, s, LineKind::Quote));
        assert_eq!(t, "> text");
    }

    #[test]
    fn selection_ending_at_line_start_excludes_next_line() {
        let (t, _) = apply("a\nb\n", 0..2, |t, s| toggle_line_kind(t, s, LineKind::Bullet));
        assert_eq!(t, "- a\nb\n");
    }

    #[test]
    fn parse_line_markers() {
        assert_eq!(parse_line("  - item").marker, LineMarker::Bullet('-'));
        assert_eq!(parse_line("12) x").marker, LineMarker::Numbered { number: 12, delimiter: ')' });
        assert_eq!(parse_line("* [X] y").marker, LineMarker::Task { bullet: '*', checked: true });
        assert_eq!(parse_line("> q").rest, "q");
        assert_eq!(parse_line("-not a list").marker, LineMarker::None);
        assert_eq!(parse_line("2024 was a year").marker, LineMarker::None);
    }

    #[test]
    fn continue_bullet_numbered_and_task() {
        let mut t = "- one".to_owned();
        let c = continue_list(&mut t, 5).unwrap();
        assert_eq!(t, "- one\n- ");
        assert_eq!(c, 8);

        let mut t = "  9. nine".to_owned();
        continue_list(&mut t, 9).unwrap();
        assert_eq!(t, "  9. nine\n  10. ");

        let mut t = "- [x] done".to_owned();
        continue_list(&mut t, 10).unwrap();
        assert_eq!(t, "- [x] done\n- [ ] ");
    }

    #[test]
    fn continue_list_ends_on_empty_item() {
        let mut t = "- one\n- ".to_owned();
        let c = continue_list(&mut t, 8).unwrap();
        assert_eq!(t, "- one\n");
        assert_eq!(c, 6);
    }

    #[test]
    fn continue_list_ignores_plain_lines() {
        let mut t = "plain".to_owned();
        assert!(continue_list(&mut t, 5).is_none());
        let mut t = "- item".to_owned();
        assert!(continue_list(&mut t, 1).is_none(), "cursor inside the marker");
    }

    #[test]
    fn link_and_image() {
        let (t, s) = apply("see docs", 4..8, insert_link);
        assert_eq!(t, "see [docs](https://)");
        assert_eq!(s, "https://");
        let (t, s) = apply("", 0..0, insert_link);
        assert_eq!(t, "[link text](https://)");
        assert_eq!(s, "link text");
        let (t, s) = apply("", 0..0, insert_image);
        assert_eq!(t, "![image](image.png)");
        assert_eq!(s, "image.png");
    }

    #[test]
    fn blocks_get_blank_lines() {
        let (t, s) = apply("text", 4..4, insert_table);
        assert!(t.starts_with("text\n\n| Column 1"));
        assert_eq!(s, "Column 1");
        let (t, _) = apply("a\n\nb", 2..2, insert_rule);
        assert_eq!(t, "a\n\n---\n\nb");
        let (t, s) = apply("let x = 1;", 0..10, insert_code_block);
        assert_eq!(t, "```\nlet x = 1;\n```");
        assert_eq!(s, "let x = 1;");
    }

    #[test]
    fn line_col_counts_chars() {
        assert_eq!(line_col("ab\nçd", 4), (2, 2));
        assert_eq!(line_col("", 0), (1, 1));
    }

    #[test]
    fn toggle_wrap_preserves_multi_span_and_double_backticks() {
        let mut t = "**a** and **b**".to_owned();
        let len = t.len();
        let r = toggle_wrap(&mut t, 0..len, "**", "bold");
        assert_eq!(t, "****a** and **b****");
        assert_eq!(r, 2..17);

        let mut c = "``a ` b``".to_owned();
        let len = c.len();
        let r = toggle_wrap(&mut c, 0..len, "`", "code");
        assert_eq!(c, "```a ` b```");
        assert_eq!(r, 1..10);
    }

    #[test]
    fn toggle_wrap_handles_multibyte_utf8_selections() {
        let mut t = "éa".to_owned();
        let r = toggle_wrap(&mut t, 0..2, "*", "italic");
        assert_eq!(t, "*éa*");
        assert_eq!(r, 1..3);

        let mut e = "😀 hello".to_owned();
        let len = e.chars().count();
        let r = toggle_wrap(&mut e, 0..len, "**", "bold");
        assert_eq!(e, "**😀 hello**");
        assert_eq!(r, 2..2 + len);
    }
}
