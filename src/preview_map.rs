//! Where things are in the preview: the document's top-level blocks (paragraphs, headings,
//! lists, tables, code…), drawn one by one so the position of each is known. That maps
//! preview positions to editor lines and back, for jumping between the two and for keeping
//! them scrolled in step block by block.

use std::ops::Range;

use pulldown_cmark::{Event, Parser};

/// A top-level block of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Bytes of the document.
    pub bytes: Range<usize>,
    /// Lines of the document (0-based, end exclusive).
    pub lines: Range<usize>,
}

/// The blocks of a document, in order, and the text of its link reference definitions
/// (`[label]: url`), which every block needs to show reference-style links.
pub fn blocks(markdown: &str) -> (Vec<Block>, String) {
    let mut parser = Parser::new_ext(markdown, crate::export::markdown_options()).into_offset_iter();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut line_of = LineCounter::new(markdown);
    for (event, range) in parser.by_ref() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    blocks.push(range);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            // Rules, HTML blocks and the like: blocks without children.
            _ if depth == 0 => blocks.push(range),
            _ => {}
        }
    }
    let mut defs: Vec<Range<usize>> = parser.reference_definitions().iter().map(|(_, d)| d.span.clone()).collect();
    defs.sort_by_key(|r| r.start);
    let defs = defs.iter().map(|r| markdown[r.clone()].trim_end()).collect::<Vec<_>>().join("\n");

    let blocks = blocks
        .into_iter()
        // Lists include the blank line after them.
        .map(|r| r.start..r.start + markdown[r.clone()].trim_end().len())
        .filter(|r| r.start < r.end)
        .map(|bytes| {
            let first = line_of.line(bytes.start);
            // The last line is the one holding the last character (not the newline after it).
            let last = line_of.line(bytes.end.saturating_sub(1).max(bytes.start));
            Block { bytes, lines: first..last + 1 }
        })
        .collect();
    (blocks, defs)
}

/// Counts lines up to increasing byte positions.
struct LineCounter<'a> {
    text: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> LineCounter<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0, line: 0 }
    }

    /// Line of byte `at` (positions must not go backwards much; it restarts if they do).
    fn line(&mut self, at: usize) -> usize {
        let at = at.min(self.text.len());
        if at < self.pos {
            self.pos = 0;
            self.line = 0;
        }
        self.line += self.text.as_bytes()[self.pos..at].iter().filter(|&&b| b == b'\n').count();
        self.pos = at;
        self.line
    }
}

/// A block as drawn: its lines and where it is in the preview (content coordinates, so 0 is
/// the top of the document).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub first_line: usize,
    pub end_line: usize,
    pub top: f32,
    pub bottom: f32,
}

/// Where in the preview `line` (fractional: 3.5 is halfway through line 3) is shown.
pub fn y_for_line(placed: &[Placed], line: f32) -> Option<f32> {
    let first = placed.first()?;
    if line <= first.first_line as f32 {
        return Some(first.top * (line / first.first_line.max(1) as f32).clamp(0.0, 1.0));
    }
    for (i, p) in placed.iter().enumerate() {
        let (start, end) = (p.first_line as f32, p.end_line as f32);
        if line < end {
            if line >= start {
                return Some(lerp(p.top, p.bottom, (line - start) / (end - start).max(1.0)));
            }
            // In the blank lines before this block.
            let prev = &placed[i - 1];
            let gap = (start - prev.end_line as f32).max(1.0);
            return Some(lerp(prev.bottom, p.top, (line - prev.end_line as f32) / gap));
        }
    }
    placed.last().map(|p| p.bottom)
}

/// Which line (fractional) is shown at `y` in the preview.
pub fn line_for_y(placed: &[Placed], y: f32) -> Option<f32> {
    let first = placed.first()?;
    if y <= first.top {
        return Some(first.first_line as f32 * (y / first.top.max(1.0)).clamp(0.0, 1.0));
    }
    for (i, p) in placed.iter().enumerate() {
        if y < p.bottom {
            if y >= p.top {
                let t = (y - p.top) / (p.bottom - p.top).max(1.0);
                return Some(lerp(p.first_line as f32, p.end_line as f32, t));
            }
            let prev = &placed[i - 1];
            let t = (y - prev.bottom) / (p.top - prev.bottom).max(1.0);
            return Some(lerp(prev.end_line as f32, p.first_line as f32, t));
        }
    }
    placed.last().map(|p| p.end_line as f32)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_into_top_level_blocks() {
        let md = "# Title\n\nA paragraph\nover two lines.\n\n- one\n- two\n  - nested\n\n---\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let (blocks, defs) = blocks(md);
        let lines: Vec<Range<usize>> = blocks.iter().map(|b| b.lines.clone()).collect();
        assert_eq!(lines, [0..1, 2..4, 5..8, 9..10, 11..14, 15..18]);
        assert_eq!(&md[blocks[2].bytes.clone()].trim_end(), &"- one\n- two\n  - nested");
        assert!(defs.is_empty());
    }

    #[test]
    fn link_definitions_are_collected() {
        let md = "See [the site][site] and [x].\n\n[site]: https://example.com \"Example\"\n[x]: ./x.md\n";
        let (blocks, defs) = blocks(md);
        assert_eq!(defs, "[site]: https://example.com \"Example\"\n[x]: ./x.md");
        // The definitions themselves draw nothing, so they aren't blocks.
        assert_eq!(blocks.len(), 1);
    }

    fn placed() -> Vec<Placed> {
        // Lines 2..4 at y 100..160, lines 6..7 at y 200..230.
        vec![
            Placed { first_line: 2, end_line: 4, top: 100.0, bottom: 160.0 },
            Placed { first_line: 6, end_line: 7, top: 200.0, bottom: 230.0 },
        ]
    }

    #[test]
    fn lines_to_positions_and_back() {
        let p = placed();
        assert_eq!(y_for_line(&p, 2.0), Some(100.0));
        assert_eq!(y_for_line(&p, 3.0), Some(130.0));
        assert_eq!(y_for_line(&p, 5.0), Some(180.0), "between blocks");
        assert_eq!(y_for_line(&p, 6.5), Some(215.0));
        assert_eq!(y_for_line(&p, 50.0), Some(230.0), "past the end");
        assert_eq!(y_for_line(&p, 0.0), Some(0.0));

        assert_eq!(line_for_y(&p, 130.0), Some(3.0));
        assert_eq!(line_for_y(&p, 215.0), Some(6.5));
        assert_eq!(line_for_y(&p, 180.0), Some(5.0));
        assert_eq!(line_for_y(&p, 999.0), Some(7.0));
        assert_eq!(line_for_y(&[], 10.0), None);
        // Round trips.
        for line in [2.0, 2.5, 3.9, 6.0, 6.75] {
            let y = y_for_line(&p, line).unwrap();
            assert!((line_for_y(&p, y).unwrap() - line).abs() < 1e-3, "{line}");
        }
    }
}
