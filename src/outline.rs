//! Document outline (table of contents) built from the Markdown headings.

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    /// Character index of the start of the heading in the source.
    pub char_offset: usize,
    /// 0-based source line of the heading.
    pub line: usize,
}

fn level_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Extract all headings (ATX and Setext) from `text`, ignoring ones inside code blocks.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut current: Option<(u8, usize, String)> = None;

    // Incremental byte -> (char, line) conversion.
    let mut scan_byte = 0;
    let mut scan_char = 0;
    let mut scan_line = 0;

    for (event, range) in Parser::new_ext(text, crate::export::markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                current = Some((level_number(level), range.start, String::new()));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start, title)) = current.take() {
                    let segment = &text[scan_byte..start];
                    scan_char += segment.chars().count();
                    scan_line += segment.matches('\n').count();
                    scan_byte = start;
                    let title = title.trim().to_owned();
                    out.push(Heading {
                        level,
                        title: if title.is_empty() { "(untitled)".to_owned() } else { title },
                        char_offset: scan_char,
                        line: scan_line,
                    });
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, _, title)) = current.as_mut() {
                    title.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, title)) = current.as_mut() {
                    title.push(' ');
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_headings_with_positions() {
        let md = "# Title\n\nText\n\n## Sub `code`\n\n```\n# not a heading\n```\n\nSetext\n======\n";
        let h = headings(md);
        assert_eq!(h.len(), 3);
        assert_eq!((h[0].level, h[0].title.as_str(), h[0].line, h[0].char_offset), (1, "Title", 0, 0));
        assert_eq!((h[1].level, h[1].title.as_str(), h[1].line), (2, "Sub code", 4));
        assert_eq!((h[2].level, h[2].title.as_str(), h[2].line), (1, "Setext", 10));
    }

    #[test]
    fn char_offsets_with_unicode() {
        let h = headings("æøå\n\n# Hej");
        assert_eq!(h[0].char_offset, 5);
    }
}
