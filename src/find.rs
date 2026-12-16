//! Find & replace on plain text. Positions are character indices.

use std::ops::Range;

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        // Simple case folding: only use single-char lowercase mappings.
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(l), None) => l,
            _ => c,
        }
    }
}

/// Find all non-overlapping occurrences of `query` in `text` (character ranges).
pub fn find_all(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let hay: Vec<char> = text.chars().map(|c| fold(c, case_sensitive)).collect();
    let needle: Vec<char> = query.chars().map(|c| fold(c, case_sensitive)).collect();
    let mut matches = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()] == needle[..] {
            matches.push(i..i + needle.len());
            i += needle.len();
        } else {
            i += 1;
        }
    }
    matches
}

/// Replace the character range `range` in `text` with `replacement`.
pub fn replace_range(text: &mut String, range: Range<usize>, replacement: &str) {
    let start = crate::editing::char_to_byte(text, range.start);
    let end = crate::editing::char_to_byte(text, range.end);
    text.replace_range(start..end, replacement);
}

/// Replace every occurrence; returns the number of replacements made.
pub fn replace_all(text: &mut String, query: &str, replacement: &str, case_sensitive: bool) -> usize {
    let matches = find_all(text, query, case_sensitive);
    if matches.is_empty() {
        return 0;
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut consumed = 0;
    for range in &matches {
        output.extend(chars.by_ref().take(range.start - consumed));
        output.push_str(replacement);
        for _ in chars.by_ref().take(range.len()) {}
        consumed = range.end;
    }
    output.extend(chars);
    *text = output;
    matches.len()
}

/// Index of the first match starting at or after `cursor` (wrapping around).
pub fn next_match(matches: &[Range<usize>], cursor: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|m| m.start >= cursor).unwrap_or(0))
}

/// Index of the last match ending at or before `cursor` (wrapping around).
pub fn prev_match(matches: &[Range<usize>], cursor: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().rposition(|m| m.end <= cursor).unwrap_or(matches.len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_case_insensitive() {
        assert_eq!(find_all("Foo foo FOO", "foo", false), vec![0..3, 4..7, 8..11]);
        assert_eq!(find_all("Foo foo FOO", "foo", true), vec![4..7]);
    }

    #[test]
    fn non_overlapping_and_unicode() {
        assert_eq!(find_all("aaaa", "aa", true), vec![0..2, 2..4]);
        assert_eq!(find_all("Ærø ærø", "ÆRØ", false), vec![0..3, 4..7]);
        assert!(find_all("abc", "", false).is_empty());
    }

    #[test]
    fn replace_all_works_with_different_lengths() {
        let mut t = "cat cat cat".to_owned();
        assert_eq!(replace_all(&mut t, "cat", "tiger", true), 3);
        assert_eq!(t, "tiger tiger tiger");
        let mut t = "ø-ø".to_owned();
        assert_eq!(replace_all(&mut t, "ø", "o", true), 2);
        assert_eq!(t, "o-o");
    }

    #[test]
    fn next_and_prev_wrap() {
        let m = vec![0..1, 5..6, 9..10];
        assert_eq!(next_match(&m, 3), Some(1));
        assert_eq!(next_match(&m, 10), Some(0));
        assert_eq!(prev_match(&m, 5), Some(0));
        assert_eq!(prev_match(&m, 0), Some(2));
        assert_eq!(next_match(&[], 0), None);
    }
}
