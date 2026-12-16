//! Lightweight Markdown syntax highlighting for the editor.
//!
//! This is intentionally simple and line based: it colours headings, list markers,
//! quotes, fenced code, inline code, emphasis and links. It never changes the text,
//! only how it is drawn, so it can't corrupt the document.

use std::ops::Range;

use egui::text::{ByteIndex, LayoutJob, LayoutSection, TextFormat};
use egui::{Color32, FontId, Stroke};

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    text: Color32,
    strong: Color32,
    heading: Color32,
    marker: Color32,
    code: Color32,
    code_bg: Color32,
    quote: Color32,
    link: Color32,
    url: Color32,
    match_bg: Color32,
    current_match_bg: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                text: Color32::from_rgb(0xD4, 0xD7, 0xDD),
                strong: Color32::WHITE,
                heading: Color32::from_rgb(0x7A, 0xB7, 0xFF),
                marker: Color32::from_rgb(0xE0, 0x9B, 0x5A),
                code: Color32::from_rgb(0x9F, 0xD6, 0x8B),
                code_bg: Color32::from_rgb(0x2A, 0x2D, 0x33),
                quote: Color32::from_rgb(0x98, 0x9F, 0xAB),
                link: Color32::from_rgb(0x6C, 0xB6, 0xFF),
                url: Color32::from_rgb(0x7D, 0x86, 0x92),
                match_bg: Color32::from_rgb(0x5C, 0x4B, 0x12),
                current_match_bg: Color32::from_rgb(0xB0, 0x6A, 0x00),
            }
        } else {
            Self {
                text: Color32::from_rgb(0x24, 0x29, 0x2F),
                strong: Color32::BLACK,
                heading: Color32::from_rgb(0x0B, 0x57, 0xC6),
                marker: Color32::from_rgb(0xB3, 0x5C, 0x00),
                code: Color32::from_rgb(0x1A, 0x7F, 0x37),
                code_bg: Color32::from_rgb(0xEF, 0xF1, 0xF3),
                quote: Color32::from_rgb(0x65, 0x6D, 0x76),
                link: Color32::from_rgb(0x09, 0x69, 0xDA),
                url: Color32::from_rgb(0x8C, 0x95, 0x9F),
                match_bg: Color32::from_rgb(0xFF, 0xF0, 0x9E),
                current_match_bg: Color32::from_rgb(0xFF, 0xC4, 0x4D),
            }
        }
    }
}

struct Builder<'a> {
    font: FontId,
    pal: &'a Palette,
    sections: Vec<(Range<usize>, TextFormat)>,
}

impl Builder<'_> {
    fn fmt(&self, color: Color32) -> TextFormat {
        TextFormat { font_id: self.font.clone(), color, ..Default::default() }
    }

    fn push(&mut self, range: Range<usize>, format: TextFormat) {
        if !range.is_empty() {
            self.sections.push((range, format));
        }
    }

    fn push_color(&mut self, range: Range<usize>, color: Color32) {
        let f = self.fmt(color);
        self.push(range, f);
    }
}

/// Is this line a fence opener/closer? Returns (fence char, fence length).
fn fence(trimmed: &str) -> Option<(char, usize)> {
    let c = trimmed.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = trimmed.chars().take_while(|&x| x == c).count();
    (n >= 3).then_some((c, n))
}

fn is_rule(trimmed: &str) -> bool {
    let t: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

/// Build a highlighted layout job for the editor.
///
/// `matches` are byte ranges to highlight (find results); `current` is the active one.
pub fn highlight(
    text: &str,
    font: FontId,
    pal: &Palette,
    matches: &[Range<usize>],
    current: Option<&Range<usize>>,
) -> LayoutJob {
    let mut b = Builder { font, pal, sections: Vec::new() };
    let mut in_fence: Option<(char, usize)> = None;

    let mut pos = 0;
    for raw_line in text.split_inclusive('\n') {
        let line_start = pos;
        pos += raw_line.len();
        let content = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let content_end = line_start + content.len();
        let trimmed = content.trim_start();
        let indent = content.len() - trimmed.len();

        if let Some((fc, flen)) = in_fence {
            let mut f = b.fmt(pal.code);
            f.background = pal.code_bg;
            b.push(line_start..pos, f);
            if fence(trimmed).is_some_and(|(c, n)| c == fc && n >= flen) && trimmed.trim_matches(fc).trim().is_empty() {
                in_fence = None;
            }
            continue;
        }

        if indent < 4
            && let Some(f) = fence(trimmed)
        {
            in_fence = Some(f);
            let mut fm = b.fmt(pal.code);
            fm.background = pal.code_bg;
            b.push(line_start..pos, fm);
            continue;
        }

        // ATX heading
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if indent < 4 && (1..=6).contains(&hashes) && (trimmed.len() == hashes || trimmed[hashes..].starts_with(' ')) {
            b.push_color(line_start..line_start + indent + hashes, pal.marker);
            b.push_color(line_start + indent + hashes..pos, pal.heading);
            continue;
        }

        if indent < 4 && is_rule(trimmed) && !trimmed.is_empty() {
            b.push_color(line_start..pos, pal.marker);
            continue;
        }

        let parsed = crate::editing::parse_line(content);
        let marker_start = line_start + parsed.indent.len();
        let rest_start = marker_start + parsed.marker_text.len();
        b.push_color(line_start..marker_start, pal.text);
        b.push_color(marker_start..rest_start, pal.marker);

        let mut base = b.fmt(pal.text);
        if parsed.marker == crate::editing::LineMarker::Quote {
            base.color = pal.quote;
            base.italics = true;
        }
        if trimmed.starts_with('|') {
            // Table row: colour the pipes.
            inline(&mut b, text, rest_start..content_end, &base, true);
        } else {
            inline(&mut b, text, rest_start..content_end, &base, false);
        }
        b.push_color(content_end..pos, pal.text);
    }

    let sections = apply_matches(text, b.sections, matches, current, pal);
    let mut job = LayoutJob { text: text.to_owned(), ..Default::default() };
    job.sections = sections
        .into_iter()
        .map(|(r, format)| LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(r.start)..ByteIndex(r.end),
            format,
        })
        .collect();
    if job.sections.is_empty() {
        // An empty job still needs a format so the cursor gets the right height.
        let f = TextFormat { font_id: b.font.clone(), color: pal.text, ..Default::default() };
        job.sections.push(LayoutSection { leading_space: 0.0, byte_range: ByteIndex(0)..ByteIndex(0), format: f });
    }
    job
}

/// Find the closing `delim` in `s` starting at `from`; returns its byte position.
fn find_closing(s: &str, from: usize, delim: &str) -> Option<usize> {
    s.get(from..)?.find(delim).map(|i| from + i)
}

fn next_delimiter(bytes: &[u8], from: usize, delimiter: u8, cached: &mut usize) -> Option<usize> {
    // Searches advance monotonically; a failed search stays cached at the end of the line.
    if *cached < from {
        *cached = bytes[from..].iter().position(|&b| b == delimiter).map_or(bytes.len(), |i| from + i);
    }
    (*cached < bytes.len()).then_some(*cached)
}

/// Highlight inline constructs inside `range` of `text`.
fn inline(b: &mut Builder<'_>, text: &str, range: Range<usize>, base: &TextFormat, table: bool) {
    let s = &text[range.clone()];
    let off = range.start;
    let bytes = s.as_bytes();
    let pal = *b.pal;
    let mut plain_start = 0;
    let mut i = 0;
    let (mut bracket, mut paren) = (0, 0);

    let flush = |b: &mut Builder<'_>, from: usize, to: usize| {
        b.push(off + from..off + to, base.clone());
    };

    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'|' if table => {
                flush(b, plain_start, i);
                b.push_color(off + i..off + i + 1, pal.marker);
                i += 1;
                plain_start = i;
            }
            b'\\' if i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() => {
                i += 2;
            }
            b'`' => {
                let run = bytes[i..].iter().take_while(|&&x| x == b'`').count();
                let delim = &s[i..i + run];
                if let Some(end) = find_closing(s, i + run, delim) {
                    flush(b, plain_start, i);
                    let mut f = b.fmt(pal.code);
                    f.background = pal.code_bg;
                    b.push(off + i..off + end + run, f);
                    i = end + run;
                    plain_start = i;
                } else {
                    i += run;
                }
            }
            b'[' | b'!' => {
                let open = if c == b'!' { i + 1 } else { i };
                if bytes.get(open) != Some(&b'[') {
                    i += 1;
                    continue;
                }
                let Some(close) = next_delimiter(bytes, open + 1, b']', &mut bracket) else {
                    i += 1;
                    continue;
                };
                if bytes.get(close + 1) == Some(&b'(')
                    && let Some(end) = next_delimiter(bytes, close + 2, b')', &mut paren)
                {
                    flush(b, plain_start, i);
                    let mut label = base.clone();
                    label.color = pal.link;
                    b.push(off + i..off + close + 1, label);
                    b.push_color(off + close + 1..off + end + 1, pal.url);
                    i = end + 1;
                    plain_start = i;
                } else {
                    i = close + 1;
                }
            }
            b'<' if s[i..].starts_with("<http") => {
                if let Some(end) = find_closing(s, i, ">") {
                    flush(b, plain_start, i);
                    b.push_color(off + i..off + end + 1, pal.link);
                    i = end + 1;
                    plain_start = i;
                } else {
                    i += 1;
                }
            }
            b'*' | b'_' | b'~' => {
                let run = bytes[i..].iter().take_while(|&&x| x == c).count();
                // `_` only counts at a word boundary; `~` needs two.
                let prev_alnum = i > 0 && (bytes[i - 1].is_ascii_alphanumeric());
                let next_space = bytes.get(i + run).is_none_or(u8::is_ascii_whitespace);
                if (c == b'_' && prev_alnum) || (c == b'~' && run < 2) || next_space {
                    i += run;
                    continue;
                }
                let n = if c == b'~' { 2 } else { run.min(3) };
                let delim = &s[i..i + n];
                let Some(end) = find_closing(s, i + n, delim) else {
                    i += run;
                    continue;
                };
                if end == i + n {
                    i += run;
                    continue;
                }
                flush(b, plain_start, i);
                let mut inner = base.clone();
                match (c, n) {
                    (b'~', _) => inner.strikethrough = Stroke::new(1.0, base.color),
                    (_, 1) => inner.italics = true,
                    (_, 2) => inner.color = pal.strong,
                    _ => {
                        inner.color = pal.strong;
                        inner.italics = true;
                    }
                }
                let mut marker = inner.clone();
                marker.color = pal.marker;
                b.push(off + i..off + i + n, marker.clone());
                b.push(off + i + n..off + end, inner);
                b.push(off + end..off + end + n, marker);
                i = end + n;
                plain_start = i;
            }
            _ => i += 1,
        }
    }
    flush(b, plain_start, bytes.len());
}

/// Split sections so that find matches get a highlighted background.
fn apply_matches(
    text: &str,
    sections: Vec<(Range<usize>, TextFormat)>,
    matches: &[Range<usize>],
    current: Option<&Range<usize>>,
    pal: &Palette,
) -> Vec<(Range<usize>, TextFormat)> {
    let mut sanitized: Vec<Range<usize>> = matches
        .iter()
        .filter(|m| {
            m.start < m.end
                && m.end <= text.len()
                && text.is_char_boundary(m.start)
                && text.is_char_boundary(m.end)
        })
        .cloned()
        .collect();
    if sanitized.is_empty() {
        return sections;
    }
    if !sanitized.windows(2).all(|w| w[0].start <= w[1].start) {
        sanitized.sort_by_key(|r| (r.start, r.end));
    }
    let mut out = Vec::with_capacity(sections.len() + sanitized.len() * 2);
    let mut mi = 0;
    for (range, format) in sections {
        let mut start = range.start;
        while start < range.end {
            while mi < sanitized.len() && sanitized[mi].end <= start {
                mi += 1;
            }
            match sanitized.get(mi) {
                Some(m) if m.start < range.end => {
                    if m.start > start {
                        out.push((start..m.start, format.clone()));
                        start = m.start;
                    }
                    let end = m.end.min(range.end);
                    let mut f = format.clone();
                    f.background = if current == Some(m) { pal.current_match_bg } else { pal.match_bg };
                    out.push((start..end, f));
                    start = end;
                }
                _ => {
                    out.push((start..range.end, format.clone()));
                    start = range.end;
                }
            }
        }
    }
    out
}

/// Everything the highlighted output depends on: text, font size, theme and find matches.
type CacheKey = (String, u32, bool, Vec<Range<usize>>, Option<Range<usize>>);

/// Layout-specific key `(wrap_width_bits, pixels_per_point_bits)`.
type GalleyKey = (u32, u32);

/// Remembers the last highlighted text and laid-out galley so idle/scroll frames
/// don't clone `LayoutJob` or re-run font layout every frame.
#[derive(Default)]
pub struct Cache {
    key: Option<CacheKey>,
    job: Option<LayoutJob>,
    galley_key: Option<GalleyKey>,
    /// Sentinel 1-glyph galley from `Fonts::layout_job`; its pointer changes the instant
    /// `Fonts::begin_pass` clears/repacks the font atlas or evicts cached galleys.
    atlas_sentinel: Option<std::sync::Arc<egui::Galley>>,
    galley: Option<std::sync::Arc<egui::Galley>>,
}

impl Cache {
    pub fn is_same_text(&self, text: &str) -> bool {
        self.key.as_ref().is_some_and(|(t, ..)| t == text)
    }

    /// Return a cached `Galley` when highlight inputs, wrap width, DPI, and font atlas
    /// generation are all unchanged; rebuild only what actually changed.
    #[allow(clippy::too_many_arguments)]
    pub fn layout(
        &mut self,
        ui: &egui::Ui,
        text: &str,
        font_size: f32,
        wrap_width: f32,
        dark: bool,
        matches: &[Range<usize>],
        current: Option<&Range<usize>>,
    ) -> std::sync::Arc<egui::Galley> {
        let job_rebuilt = self.ensure_job(text, font_size, dark, matches, current);
        let sentinel = ui.fonts_mut(|f| {
            f.layout_job(LayoutJob::simple_singleline(
                "a".to_owned(),
                FontId::monospace(12.0),
                Color32::WHITE,
            ))
        });
        let same_atlas = self
            .atlas_sentinel
            .as_ref()
            .is_some_and(|prev| std::sync::Arc::ptr_eq(prev, &sentinel));
        let gkey = (wrap_width.to_bits(), ui.ctx().pixels_per_point().to_bits());
        if !job_rebuilt
            && same_atlas
            && self.galley_key == Some(gkey)
            && let Some(galley) = &self.galley
        {
            return std::sync::Arc::clone(galley);
        }
        let mut job = self.job.clone().unwrap_or_default();
        job.wrap.max_width = wrap_width;
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        self.galley_key = Some(gkey);
        self.atlas_sentinel = Some(sentinel);
        self.galley = Some(std::sync::Arc::clone(&galley));
        galley
    }

    fn ensure_job(
        &mut self,
        text: &str,
        font_size: f32,
        dark: bool,
        matches: &[Range<usize>],
        current: Option<&Range<usize>>,
    ) -> bool {
        let hit = self.key.as_ref().is_some_and(|(t, size, d, m, c)| {
            *size == font_size.to_bits() && *d == dark && t == text && m == matches && c.as_ref() == current
        });
        if !hit || self.job.is_none() {
            let job = highlight(text, FontId::monospace(font_size), &Palette::new(dark), matches, current);
            self.key = Some((text.to_owned(), font_size.to_bits(), dark, matches.to_vec(), current.cloned()));
            self.job = Some(job);
            self.galley = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(job: &LayoutJob) -> bool {
        // Sections must be contiguous and cover the whole text.
        let mut pos = 0;
        for s in &job.sections {
            if s.byte_range.start.0 != pos {
                return false;
            }
            pos = s.byte_range.end.0;
        }
        pos == job.text.len()
    }

    #[test]
    fn sections_cover_text() {
        let samples = [
            "",
            "plain",
            "# Heading\n\nSome **bold** and *it* and `code` and [link](http://x).\n",
            "- [ ] task\n> quote _x_\n\n```rust\nfn main() {}\n```\n| a | b |\n---\n",
            "unclosed **bold and `code\nø æ å ~~del~~ <https://a.b>",
            "snake_case_word * lone star ** and \\*escaped\\*",
        ];
        for s in samples {
            let job = highlight(s, FontId::monospace(14.0), &Palette::new(true), &[], None);
            assert!(covered(&job) || s.is_empty(), "not covered: {s:?}");
        }
    }

    #[test]
    fn unmatched_link_delimiters_do_not_hide_surrounding_formatting() {
        let text = format!("[valid](url) {} {} *em*\n", "[label](".repeat(32_768), "[".repeat(32_768));
        let pal = Palette::new(true);
        let job = highlight(&text, FontId::monospace(14.0), &pal, &[], None);
        assert!(covered(&job));
        assert!(job.sections.iter().any(|s| s.format.color == pal.url));
        assert!(job.sections.iter().any(|s| s.format.italics));
    }

    #[test]
    fn matches_split_sections() {
        let text = "find me # not heading, find";
        let matches = vec![0..4, 23..27];
        let job = highlight(text, FontId::monospace(14.0), &Palette::new(false), &matches, Some(&matches[1]));
        assert!(covered(&job));
        let bg: Vec<_> = job
            .sections
            .iter()
            .filter(|s| s.format.background != Color32::TRANSPARENT)
            .map(|s| s.byte_range.start.0..s.byte_range.end.0)
            .collect();
        assert_eq!(bg, vec![0..4, 23..27]);
    }

    #[test]
    fn apply_matches_ignores_inverted_ranges() {
        let inverted = Range { start: 5, end: 2 };
        let job = highlight("hello world", FontId::monospace(14.0), &Palette::new(false), &[inverted, 6..11], None);
        assert!(covered(&job));
    }
}
