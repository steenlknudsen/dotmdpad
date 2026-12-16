//! Markdown -> OpenDocument Text (.odt) export.
//!
//! An `.odt` file is a ZIP archive with an uncompressed `mimetype` entry first, a manifest,
//! and XML parts (`content.xml`, `styles.xml`, `meta.xml`). Images referenced by the document
//! are embedded under `Pictures/`. Everything here is pure Rust, so it works on the web too.

use std::collections::HashMap;
use std::io::{Cursor, Write};

use pulldown_cmark::{Alignment, BlockQuoteKind, Event, Parser, Tag, TagEnd};

use crate::settings::PaperSize;

const MIME: &str = "application/vnd.oasis.opendocument.text";

/// Placeholder delimiters for footnote references (stripped from user text by `escape`).
const FN_START: char = '\u{1}';
const FN_END: char = '\u{2}';

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const STRIKE: u8 = 4;
const CODE: u8 = 8;

/// Escape text for XML, dropping characters that XML 1.0 does not allow.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Escape text keeping every space and tab (ODF collapses runs of whitespace otherwise).
fn escape_preserving_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut spaces = 0usize;
    let mut at_start = true;
    let flush = |out: &mut String, spaces: &mut usize, at_start: bool| {
        if *spaces == 0 {
            return;
        }
        // A leading space would be dropped, and so would all but one in a run.
        if at_start {
            out.push_str(&format!("<text:s text:c=\"{}\"/>", *spaces));
        } else {
            out.push(' ');
            if *spaces > 1 {
                out.push_str(&format!("<text:s text:c=\"{}\"/>", *spaces - 1));
            }
        }
        *spaces = 0;
    };
    for c in s.chars() {
        match c {
            ' ' => spaces += 1,
            '\t' => {
                flush(&mut out, &mut spaces, at_start);
                out.push_str("<text:tab/>");
                at_start = false;
            }
            _ => {
                flush(&mut out, &mut spaces, at_start);
                out.push_str(&escape(&c.to_string()));
                at_start = false;
            }
        }
    }
    flush(&mut out, &mut spaces, at_start);
    out
}

/// Remove HTML tags, keeping the text (used for raw HTML blocks).
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

struct Picture {
    path: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

struct TableState {
    aligns: Vec<Alignment>,
    col: usize,
    in_head: bool,
}

struct ImageState {
    url: String,
    alt: String,
}

struct ListState {
    numbered: bool,
    start: u64,
    first_item: bool,
    /// Byte offset in the output of this list's style name (so a bullet list can be
    /// switched to the checklist style once we see it's a task list).
    style_pos: usize,
    task: bool,
}

/// Bullet and checklist style names have the same length so they can be swapped in place.
const BULLET_STYLE: &str = "L_bullet";
const CHECKLIST_STYLE: &str = "L_checks";

struct Writer<'a> {
    out: String,
    saved: Vec<String>,
    /// Closing tag of the open paragraph or heading, if any.
    open_para: Option<&'static str>,
    quote_depth: usize,
    lists: Vec<ListState>,
    in_footnote: bool,
    footnote_label: Option<String>,
    footnotes: HashMap<String, String>,
    table: Option<TableState>,
    table_count: usize,
    style: u8,
    inline_styles: Vec<u8>,
    image: Option<ImageState>,
    code_block: Option<String>,
    pictures: Vec<Picture>,
    resolve_image: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    text_width_cm: f32,
}

impl Writer<'_> {
    fn para_style(&self) -> String {
        if let Some(t) = &self.table {
            let align = match t.aligns.get(t.col).copied().unwrap_or(Alignment::None) {
                Alignment::Center => "C",
                Alignment::Right => "R",
                Alignment::Left | Alignment::None => "L",
            };
            return format!("{}_{align}", if t.in_head { "CellH" } else { "Cell" });
        }
        if self.in_footnote {
            return "Footnote".to_owned();
        }
        if self.quote_depth > 0 {
            return format!("Quote_{}", self.quote_depth.min(4));
        }
        if !self.lists.is_empty() {
            return "List_20_Paragraph".to_owned();
        }
        "Text_20_body".to_owned()
    }

    fn ensure_para(&mut self) {
        if self.open_para.is_none() {
            let style = self.para_style();
            self.out.push_str(&format!("<text:p text:style-name=\"{style}\">"));
            self.open_para = Some("</text:p>");
        }
    }

    fn close_para(&mut self) {
        if let Some(end) = self.open_para.take() {
            self.out.push_str(end);
        }
    }

    fn run(&mut self, text: &str) {
        let flags = self.style;
        let body = if flags & CODE != 0 { escape_preserving_spaces(text) } else { escape(text) };
        if flags == 0 {
            self.out.push_str(&body);
        } else {
            self.out.push_str(&format!("<text:span text:style-name=\"T{flags}\">{body}</text:span>"));
        }
    }

    fn push_inline_style(&mut self, style: u8) {
        self.inline_styles.push(self.style);
        self.style |= style;
    }

    fn image(&mut self, state: ImageState) {
        self.ensure_para();
        let picture = (self.resolve_image)(&state.url).and_then(|bytes| {
            let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().ok()?;
            let (ext, mime) = match reader.format()? {
                image::ImageFormat::Png => ("png", "image/png"),
                image::ImageFormat::Jpeg => ("jpg", "image/jpeg"),
                image::ImageFormat::Gif => ("gif", "image/gif"),
                image::ImageFormat::Bmp => ("bmp", "image/bmp"),
                image::ImageFormat::WebP => ("webp", "image/webp"),
                _ => return None,
            };
            let (w, h) = reader.into_dimensions().ok()?;
            Some((bytes, ext, mime, w, h))
        });
        let Some((bytes, ext, mime, w, h)) = picture else {
            // Not available (remote URL, missing file, unsupported format): keep the alt text.
            let alt = if state.alt.is_empty() { state.url.clone() } else { state.alt.clone() };
            let saved = self.style;
            self.style |= ITALIC;
            self.run(&format!("[{alt}]"));
            self.style = saved;
            return;
        };
        let n = self.pictures.len() + 1;
        let path = format!("Pictures/image{n}.{ext}");
        // 96 dpi, scaled down to the text width.
        let mut width = w as f32 * 2.54 / 96.0;
        let mut height = h as f32 * 2.54 / 96.0;
        if width > self.text_width_cm {
            height *= self.text_width_cm / width;
            width = self.text_width_cm;
        }
        self.out.push_str(&format!(
            "<draw:frame draw:style-name=\"fr1\" draw:name=\"Image{n}\" text:anchor-type=\"as-char\" \
             svg:width=\"{width:.3}cm\" svg:height=\"{height:.3}cm\" draw:z-index=\"0\">\
             <draw:image xlink:href=\"{path}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\" draw:mime-type=\"{mime}\"/>\
             <svg:title>{}</svg:title></draw:frame>",
            escape(&state.alt)
        ));
        self.pictures.push(Picture { path, mime, bytes });
    }

    fn event(&mut self, event: Event<'_>) {
        // Inside an image, text is its alt text; inside a code block, it's the code.
        if let Some(img) = self.image.as_mut() {
            match event {
                Event::Text(t) | Event::Code(t) => img.alt.push_str(&t),
                Event::End(TagEnd::Image) => {
                    let state = self.image.take().expect("image state");
                    self.image(state);
                }
                _ => {}
            }
            return;
        }
        if let Some(code) = self.code_block.as_mut() {
            match event {
                Event::Text(t) => code.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let code = self.code_block.take().unwrap_or_default();
                    let lines: Vec<String> =
                        code.trim_end_matches('\n').split('\n').map(escape_preserving_spaces).collect();
                    self.out.push_str("<text:p text:style-name=\"Preformatted_20_Text\">");
                    self.out.push_str(&lines.join("<text:line-break/>"));
                    self.out.push_str("</text:p>");
                }
                _ => {}
            }
            return;
        }

        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => {
                self.ensure_para();
                self.run(&t);
            }
            Event::Code(t) => {
                self.ensure_para();
                let saved = self.style;
                self.style |= CODE;
                self.run(&t);
                self.style = saved;
            }
            Event::SoftBreak => {
                self.ensure_para();
                self.out.push(' ');
            }
            Event::HardBreak => {
                self.ensure_para();
                self.out.push_str("<text:line-break/>");
            }
            Event::Rule => {
                self.close_para();
                self.out.push_str("<text:p text:style-name=\"Horizontal_20_Line\"/>");
            }
            Event::TaskListMarker(checked) => {
                // The checkbox replaces the bullet: switch the list to the checklist style.
                if let Some(list) = self.lists.last_mut()
                    && !list.numbered
                    && !list.task
                {
                    let range = list.style_pos..list.style_pos + BULLET_STYLE.len();
                    if self.out.get(range.clone()) == Some(BULLET_STYLE) {
                        self.out.replace_range(range, CHECKLIST_STYLE);
                        list.task = true;
                    }
                }
                self.ensure_para();
                self.out.push_str(if checked { "☑ " } else { "☐ " });
            }
            Event::FootnoteReference(label) => {
                self.ensure_para();
                self.out.push(FN_START);
                self.out.push_str(&escape(&label));
                self.out.push(FN_END);
            }
            Event::InlineHtml(html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag.starts_with("<br") {
                    self.ensure_para();
                    self.out.push_str("<text:line-break/>");
                }
            }
            Event::Html(html) => {
                if html.trim_start().starts_with("<!--") {
                    return;
                }
                let text = strip_tags(&html);
                if !text.trim().is_empty() {
                    self.ensure_para();
                    self.run(text.trim());
                    self.close_para();
                }
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                self.ensure_para();
                self.run(&t);
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.close_para();
                self.ensure_para();
            }
            Tag::Heading { level, .. } => {
                self.close_para();
                let n = level as usize;
                if self.table.is_some() || !self.lists.is_empty() || self.quote_depth > 0 {
                    // Headings nested in other blocks are rendered as bold paragraphs.
                    self.ensure_para();
                    self.style |= BOLD;
                } else {
                    self.out.push_str(&format!(
                        "<text:h text:style-name=\"Heading_20_{n}\" text:outline-level=\"{n}\">"
                    ));
                    self.open_para = Some("</text:h>");
                }
            }
            Tag::BlockQuote(kind) => {
                self.close_para();
                self.quote_depth += 1;
                if let Some(kind) = kind {
                    let label = match kind {
                        BlockQuoteKind::Note => "Note",
                        BlockQuoteKind::Tip => "Tip",
                        BlockQuoteKind::Important => "Important",
                        BlockQuoteKind::Warning => "Warning",
                        BlockQuoteKind::Caution => "Caution",
                    };
                    self.ensure_para();
                    let saved = self.style;
                    self.style = BOLD;
                    self.run(label);
                    self.style = saved;
                    self.close_para();
                }
            }
            Tag::CodeBlock(_) => {
                self.close_para();
                self.code_block = Some(String::new());
            }
            Tag::List(start) => {
                self.close_para();
                let numbered = start.is_some();
                let prefix = "<text:list text:style-name=\"";
                let style_pos = self.out.len() + prefix.len();
                let style = if numbered { "L_num" } else { BULLET_STYLE };
                self.out.push_str(&format!("{prefix}{style}\">"));
                self.lists.push(ListState {
                    numbered,
                    start: start.unwrap_or(1),
                    first_item: true,
                    style_pos,
                    task: false,
                });
            }
            Tag::Item => {
                self.close_para();
                match self.lists.last_mut() {
                    Some(l) if l.first_item && l.numbered && l.start != 1 => {
                        self.out.push_str(&format!("<text:list-item text:start-value=\"{}\">", l.start));
                    }
                    _ => self.out.push_str("<text:list-item>"),
                }
                if let Some(l) = self.lists.last_mut() {
                    l.first_item = false;
                }
            }
            Tag::FootnoteDefinition(label) => {
                self.close_para();
                self.saved.push(std::mem::take(&mut self.out));
                self.in_footnote = true;
                self.footnote_label = Some(escape(&label));
            }
            Tag::Table(aligns) => {
                self.close_para();
                self.table_count += 1;
                let cols = aligns.len().max(1);
                self.out.push_str(&format!(
                    "<table:table table:name=\"Table{}\" table:style-name=\"Tbl\">\
                     <table:table-column table:style-name=\"TblCol\" table:number-columns-repeated=\"{cols}\"/>",
                    self.table_count
                ));
                self.table = Some(TableState { aligns, col: 0, in_head: false });
            }
            Tag::TableHead => {
                self.out.push_str("<table:table-header-rows><table:table-row>");
                if let Some(t) = self.table.as_mut() {
                    t.in_head = true;
                    t.col = 0;
                }
            }
            Tag::TableRow => {
                self.out.push_str("<table:table-row>");
                if let Some(t) = self.table.as_mut() {
                    t.col = 0;
                }
            }
            Tag::TableCell => {
                self.close_para();
                self.out.push_str("<table:table-cell table:style-name=\"TblCell\" office:value-type=\"string\">");
            }
            Tag::Emphasis => self.push_inline_style(ITALIC),
            Tag::Strong => self.push_inline_style(BOLD),
            Tag::Strikethrough => self.push_inline_style(STRIKE),
            Tag::Link { dest_url, .. } => {
                self.ensure_para();
                self.out.push_str(&format!(
                    "<text:a xlink:type=\"simple\" xlink:href=\"{}\" text:style-name=\"Internet_20_link\" \
                     text:visited-style-name=\"Internet_20_link\">",
                    escape(&dest_url)
                ));
            }
            Tag::Image { dest_url, .. } => {
                self.image = Some(ImageState { url: dest_url.to_string(), alt: String::new() });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.close_para(),
            TagEnd::Heading(_) => {
                self.close_para();
                if self.table.is_some() || !self.lists.is_empty() || self.quote_depth > 0 {
                    self.style &= !BOLD;
                }
            }
            TagEnd::BlockQuote(_) => {
                self.close_para();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::List(_) => {
                self.close_para();
                self.lists.pop();
                self.out.push_str("</text:list>");
            }
            TagEnd::Item => {
                self.close_para();
                self.out.push_str("</text:list-item>");
            }
            TagEnd::FootnoteDefinition => {
                self.close_para();
                let body = std::mem::replace(&mut self.out, self.saved.pop().unwrap_or_default());
                self.in_footnote = false;
                if let Some(label) = self.footnote_label.take() {
                    self.footnotes.insert(label, body);
                }
            }
            TagEnd::Table => {
                self.close_para();
                self.table = None;
                self.out.push_str("</table:table>");
            }
            TagEnd::TableHead => {
                self.out.push_str("</table:table-row></table:table-header-rows>");
                if let Some(t) = self.table.as_mut() {
                    t.in_head = false;
                }
            }
            TagEnd::TableRow => self.out.push_str("</table:table-row>"),
            TagEnd::TableCell => {
                self.ensure_para();
                self.close_para();
                self.out.push_str("</table:table-cell>");
                if let Some(t) = self.table.as_mut() {
                    t.col += 1;
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.style = self.inline_styles.pop().unwrap_or(self.style);
            }
            TagEnd::Link => {
                self.ensure_para();
                self.out.push_str("</text:a>");
            }
            _ => {}
        }
    }

    /// Replace footnote placeholders with real ODF notes, numbered in reading order.
    fn finish(mut self) -> (String, Vec<Picture>) {
        self.close_para();
        let mut body = String::with_capacity(self.out.len());
        let mut rest = self.out.as_str();
        let mut number = 0;
        while let Some(start) = rest.find(FN_START) {
            body.push_str(&rest[..start]);
            let after = &rest[start + FN_START.len_utf8()..];
            let end = after.find(FN_END).unwrap_or(after.len());
            let label = &after[..end];
            match self.footnotes.get(label) {
                Some(note) => {
                    number += 1;
                    // Nested references inside a note can't become notes themselves.
                    let note = note.replace(FN_START, "[").replace(FN_END, "]");
                    body.push_str(&format!(
                        "<text:note text:id=\"ftn{number}\" text:note-class=\"footnote\">\
                         <text:note-citation>{number}</text:note-citation><text:note-body>{note}</text:note-body></text:note>"
                    ));
                }
                None => body.push_str(&format!("[{label}]")),
            }
            rest = after.get(end + FN_END.len_utf8()..).unwrap_or("");
        }
        body.push_str(rest);
        if body.is_empty() {
            body.push_str("<text:p text:style-name=\"Text_20_body\"/>");
        }
        (body, self.pictures)
    }
}

const NAMESPACES: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" ",
    "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
    "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" ",
    "xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
    "xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" ",
    "xmlns:xlink=\"http://www.w3.org/1999/xlink\" ",
    "xmlns:dc=\"http://purl.org/dc/elements/1.1/\" ",
    "xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" ",
    "xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\""
);

const FONT_DECLS: &str = "<office:font-face-decls>\
<style:font-face style:name=\"Liberation Sans\" svg:font-family=\"&apos;Liberation Sans&apos;\" style:font-family-generic=\"swiss\" style:font-pitch=\"variable\"/>\
<style:font-face style:name=\"Liberation Mono\" svg:font-family=\"&apos;Liberation Mono&apos;\" style:font-family-generic=\"modern\" style:font-pitch=\"fixed\"/>\
</office:font-face-decls>";

fn content_xml(body: &str) -> String {
    let mut auto = String::new();
    // Text styles for every combination of bold/italic/strike/code.
    for flags in 1..16u8 {
        let mut props = String::new();
        if flags & BOLD != 0 {
            props.push_str(" fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"");
        }
        if flags & ITALIC != 0 {
            props.push_str(" fo:font-style=\"italic\" style:font-style-asian=\"italic\" style:font-style-complex=\"italic\"");
        }
        if flags & STRIKE != 0 {
            props.push_str(" style:text-line-through-style=\"solid\" style:text-line-through-type=\"single\"");
        }
        if flags & CODE != 0 {
            props.push_str(" style:font-name=\"Liberation Mono\" fo:font-size=\"90%\" fo:background-color=\"#eff1f3\"");
        }
        auto.push_str(&format!(
            "<style:style style:name=\"T{flags}\" style:family=\"text\"><style:text-properties{props}/></style:style>"
        ));
    }
    for (i, margin) in [1.0f32, 1.8, 2.6, 3.4].iter().enumerate() {
        auto.push_str(&format!(
            "<style:style style:name=\"Quote_{}\" style:family=\"paragraph\" style:parent-style-name=\"Quotations\">\
             <style:paragraph-properties fo:margin-left=\"{margin}cm\"/></style:style>",
            i + 1
        ));
    }
    for (prefix, parent) in [("Cell", "Table_20_Contents"), ("CellH", "Table_20_Heading")] {
        for (suffix, align) in [("L", "start"), ("C", "center"), ("R", "end")] {
            auto.push_str(&format!(
                "<style:style style:name=\"{prefix}_{suffix}\" style:family=\"paragraph\" style:parent-style-name=\"{parent}\">\
                 <style:paragraph-properties fo:text-align=\"{align}\"/></style:style>"
            ));
        }
    }
    auto.push_str(
        "<style:style style:name=\"Tbl\" style:family=\"table\">\
         <style:table-properties table:align=\"margins\" fo:margin-top=\"0.1cm\" fo:margin-bottom=\"0.3cm\"/></style:style>\
         <style:style style:name=\"TblCol\" style:family=\"table-column\"/>\
         <style:style style:name=\"TblCell\" style:family=\"table-cell\">\
         <style:table-cell-properties fo:padding=\"0.1cm\" fo:border=\"0.5pt solid #d1d9e0\"/></style:style>\
         <style:style style:name=\"fr1\" style:family=\"graphic\" style:parent-style-name=\"Graphics\">\
         <style:graphic-properties style:vertical-pos=\"top\" style:vertical-rel=\"baseline\"/></style:style>",
    );

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NAMESPACES} office:version=\"1.3\">\
         {FONT_DECLS}<office:automatic-styles>{auto}</office:automatic-styles>\
         <office:body><office:text>{body}</office:text></office:body></office:document-content>"
    )
}

fn bullet_list_style(name: &str, display: &str, checklist: bool) -> String {
    let mut s = format!("<text:list-style style:name=\"{name}\" style:display-name=\"{display}\">");
    let bullets = ['•', '◦', '▪'];
    for level in 1..=10 {
        let indent = 0.635 * level as f32;
        // A checklist shows the ☐/☑ from the text instead of a bullet: use an invisible
        // label and start the text where the bullet would have been.
        let (bullet, alignment) = if checklist {
            let start = indent - 0.635 + 0.15;
            ('\u{00A0}', format!("text:label-followed-by=\"nothing\" fo:text-indent=\"0cm\" fo:margin-left=\"{start:.3}cm\""))
        } else {
            (
                bullets[(level - 1) % bullets.len()],
                format!(
                    "text:label-followed-by=\"listtab\" text:list-tab-stop-position=\"{indent:.3}cm\" \
                     fo:text-indent=\"-0.635cm\" fo:margin-left=\"{indent:.3}cm\""
                ),
            )
        };
        s.push_str(&format!(
            "<text:list-level-style-bullet text:level=\"{level}\" text:bullet-char=\"{bullet}\">\
             <style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\">\
             <style:list-level-label-alignment {alignment}/></style:list-level-properties>\
             </text:list-level-style-bullet>"
        ));
    }
    s.push_str("</text:list-style>");
    s
}

fn list_styles() -> String {
    let mut s = bullet_list_style(BULLET_STYLE, "Bullet list", false);
    s.push_str(&bullet_list_style(CHECKLIST_STYLE, "Checklist", true));
    s.push_str("<text:list-style style:name=\"L_num\" style:display-name=\"Numbered list\">");
    for level in 1..=10 {
        let indent = 0.635 * level as f32;
        s.push_str(&format!(
            "<text:list-level-style-number text:level=\"{level}\" style:num-suffix=\".\" style:num-format=\"1\">\
             <style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\">\
             <style:list-level-label-alignment text:label-followed-by=\"listtab\" text:list-tab-stop-position=\"{indent:.3}cm\" \
             fo:text-indent=\"-0.635cm\" fo:margin-left=\"{indent:.3}cm\"/></style:list-level-properties>\
             </text:list-level-style-number>"
        ));
    }
    s.push_str("</text:list-style>");
    s
}

fn styles_xml(paper: PaperSize) -> String {
    let (w, h) = paper.size_cm();
    let mut headings = String::new();
    for (level, size) in [(1, "20pt"), (2, "16pt"), (3, "13.5pt"), (4, "12pt"), (5, "11pt"), (6, "10.5pt")] {
        let border = if level <= 2 {
            " fo:border-bottom=\"0.5pt solid #d1d9e0\" fo:padding-bottom=\"0.1cm\""
        } else {
            ""
        };
        headings.push_str(&format!(
            "<style:style style:name=\"Heading_20_{level}\" style:display-name=\"Heading {level}\" style:family=\"paragraph\" \
             style:parent-style-name=\"Heading\" style:next-style-name=\"Text_20_body\" style:default-outline-level=\"{level}\" style:class=\"text\">\
             <style:paragraph-properties{border}/>\
             <style:text-properties fo:font-size=\"{size}\" fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"/></style:style>"
        ));
    }
    let mut outline = String::from("<text:outline-style style:name=\"Outline\">");
    for level in 1..=10 {
        outline.push_str(&format!("<text:outline-level-style text:level=\"{level}\" style:num-format=\"\"/>"));
    }
    outline.push_str("</text:outline-style>");

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NAMESPACES} office:version=\"1.3\">{FONT_DECLS}\
<office:styles>\
<style:default-style style:family=\"paragraph\">\
<style:paragraph-properties style:writing-mode=\"page\"/>\
<style:text-properties style:font-name=\"Liberation Sans\" fo:font-size=\"11pt\" fo:color=\"#1f2328\" fo:hyphenate=\"false\"/>\
</style:default-style>\
<style:default-style style:family=\"graphic\"><style:graphic-properties style:wrap=\"none\"/></style:default-style>\
<style:style style:name=\"Standard\" style:family=\"paragraph\" style:class=\"text\"/>\
<style:style style:name=\"Text_20_body\" style:display-name=\"Text body\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"text\">\
<style:paragraph-properties fo:margin-top=\"0cm\" fo:margin-bottom=\"0.25cm\" fo:line-height=\"125%\"/></style:style>\
<style:style style:name=\"List_20_Paragraph\" style:display-name=\"List Paragraph\" style:family=\"paragraph\" style:parent-style-name=\"Text_20_body\" style:class=\"list\">\
<style:paragraph-properties fo:margin-bottom=\"0.1cm\"/></style:style>\
<style:style style:name=\"Heading\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:next-style-name=\"Text_20_body\" style:class=\"text\">\
<style:paragraph-properties fo:margin-top=\"0.42cm\" fo:margin-bottom=\"0.21cm\" fo:keep-with-next=\"always\"/></style:style>\
{headings}\
<style:style style:name=\"Quotations\" style:family=\"paragraph\" style:parent-style-name=\"Text_20_body\" style:class=\"html\">\
<style:paragraph-properties fo:margin-left=\"1cm\" fo:padding-left=\"0.25cm\" fo:border-left=\"2.25pt solid #d1d9e0\"/>\
<style:text-properties fo:color=\"#59636e\"/></style:style>\
<style:style style:name=\"Preformatted_20_Text\" style:display-name=\"Preformatted Text\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\">\
<style:paragraph-properties fo:margin-top=\"0.1cm\" fo:margin-bottom=\"0.3cm\" fo:padding=\"0.25cm\" fo:background-color=\"#f6f8fa\" fo:border=\"0.5pt solid #e3e6ea\"/>\
<style:text-properties style:font-name=\"Liberation Mono\" fo:font-size=\"9.5pt\"/></style:style>\
<style:style style:name=\"Table_20_Contents\" style:display-name=\"Table Contents\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\"/>\
<style:style style:name=\"Table_20_Heading\" style:display-name=\"Table Heading\" style:family=\"paragraph\" style:parent-style-name=\"Table_20_Contents\" style:class=\"extra\">\
<style:text-properties fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"/></style:style>\
<style:style style:name=\"Footnote\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\">\
<style:paragraph-properties fo:margin-left=\"0.5cm\" fo:text-indent=\"-0.5cm\"/>\
<style:text-properties fo:font-size=\"9pt\"/></style:style>\
<style:style style:name=\"Horizontal_20_Line\" style:display-name=\"Horizontal Line\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\">\
<style:paragraph-properties fo:margin-top=\"0.2cm\" fo:margin-bottom=\"0.4cm\" fo:border-bottom=\"1pt solid #d1d9e0\" fo:padding=\"0cm\"/>\
<style:text-properties fo:font-size=\"4pt\"/></style:style>\
<style:style style:name=\"Internet_20_link\" style:display-name=\"Internet link\" style:family=\"text\">\
<style:text-properties fo:color=\"#0969da\" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"/></style:style>\
<style:style style:name=\"Graphics\" style:family=\"graphic\"/>\
{outline}{lists}\
</office:styles>\
<office:automatic-styles><style:page-layout style:name=\"pm1\">\
<style:page-layout-properties fo:page-width=\"{w}cm\" fo:page-height=\"{h}cm\" style:print-orientation=\"portrait\" \
fo:margin-top=\"2cm\" fo:margin-bottom=\"2cm\" fo:margin-left=\"2cm\" fo:margin-right=\"2cm\"/>\
</style:page-layout></office:automatic-styles>\
<office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"pm1\"/></office:master-styles>\
</office:document-styles>",
        lists = list_styles()
    )
}

fn meta_xml(title: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-meta {NAMESPACES} office:version=\"1.3\">\
         <office:meta><meta:generator>dotMDpad/{}</meta:generator><dc:title>{}</dc:title></office:meta></office:document-meta>",
        env!("CARGO_PKG_VERSION"),
        escape(title)
    )
}

fn manifest_xml(pictures: &[Picture]) -> String {
    let mut entries = String::new();
    for p in pictures {
        entries.push_str(&format!(
            "<manifest:file-entry manifest:full-path=\"{}\" manifest:media-type=\"{}\"/>",
            p.path, p.mime
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"{MIME}\"/>\
         <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"styles.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"meta.xml\" manifest:media-type=\"text/xml\"/>\
         {entries}</manifest:manifest>"
    )
}

/// Convert Markdown to an `.odt` file.
///
/// `resolve_image` returns the bytes of an image given its URL as written in the Markdown
/// (or `None` if it can't be loaded, in which case the alt text is used).
pub fn markdown_to_odt(
    markdown: &str,
    title: &str,
    paper: PaperSize,
    resolve_image: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let (page_width, _) = paper.size_cm();
    let mut writer = Writer {
        out: String::with_capacity(markdown.len() * 2),
        saved: Vec::new(),
        open_para: None,
        quote_depth: 0,
        lists: Vec::new(),
        in_footnote: false,
        footnote_label: None,
        footnotes: HashMap::new(),
        table: None,
        table_count: 0,
        style: 0,
        inline_styles: Vec::new(),
        image: None,
        code_block: None,
        pictures: Vec::new(),
        resolve_image,
        text_width_cm: page_width - 4.0,
    };
    for event in Parser::new_ext(markdown, crate::export::markdown_options()) {
        writer.event(event);
    }
    let (body, pictures) = writer.finish();

    let err = |e: zip::result::ZipError| format!("Could not create the document: {e}");
    let io_err = |e: std::io::Error| format!("Could not create the document: {e}");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    // The mimetype entry must come first and be stored uncompressed.
    zip.start_file("mimetype", stored).map_err(err)?;
    zip.write_all(MIME.as_bytes()).map_err(io_err)?;
    for (name, data) in [
        ("content.xml", content_xml(&body)),
        ("styles.xml", styles_xml(paper)),
        ("meta.xml", meta_xml(title)),
        ("META-INF/manifest.xml", manifest_xml(&pictures)),
    ] {
        zip.start_file(name, deflated).map_err(err)?;
        zip.write_all(data.as_bytes()).map_err(io_err)?;
    }
    for p in &pictures {
        zip.start_file(p.path.as_str(), stored).map_err(err)?;
        zip.write_all(&p.bytes).map_err(io_err)?;
    }
    Ok(zip.finish().map_err(err)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn no_images(_: &str) -> Option<Vec<u8>> {
        None
    }

    fn unzip(bytes: &[u8]) -> zip::ZipArchive<Cursor<&[u8]>> {
        zip::ZipArchive::new(Cursor::new(bytes)).expect("valid zip")
    }

    fn read(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> String {
        let mut s = String::new();
        archive.by_name(name).expect(name).read_to_string(&mut s).unwrap();
        s
    }

    fn assert_well_formed(xml: &str) {
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut depth = 0i32;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(_)) => depth += 1,
                Ok(quick_xml::events::Event::End(_)) => depth -= 1,
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => {}
                Err(e) => panic!("malformed XML at {}: {e}\n{xml}", reader.buffer_position()),
            }
            assert!(depth >= 0, "unbalanced XML");
        }
        assert_eq!(depth, 0, "unclosed elements");
    }

    fn content_of(md: &str) -> String {
        let odt = markdown_to_odt(md, "Test", PaperSize::A4, &no_images).unwrap();
        let mut archive = unzip(&odt);
        read(&mut archive, "content.xml")
    }

    #[test]
    fn package_structure_is_valid() {
        let odt = markdown_to_odt("# Hi", "T", PaperSize::Letter, &no_images).unwrap();
        // mimetype first, uncompressed, readable at a fixed offset (as ODF requires).
        assert_eq!(&odt[30..38], b"mimetype");
        assert_eq!(&odt[38..38 + MIME.len()], MIME.as_bytes());
        let mut archive = unzip(&odt);
        assert_eq!(archive.by_index(0).unwrap().compression(), zip::CompressionMethod::Stored);
        for part in ["content.xml", "styles.xml", "meta.xml", "META-INF/manifest.xml"] {
            assert_well_formed(&read(&mut archive, part));
        }
        assert!(read(&mut archive, "styles.xml").contains("fo:page-width=\"21.59cm\""));
    }

    #[test]
    fn converts_all_block_types_to_well_formed_xml() {
        let md = "# Title\n\nText with **bold**, *italic*, ~~gone~~, `co  de` and [a link](https://x.y?a=1&b=2).\n\n\
                  > quote\n> > nested\n\n> [!WARNING]\n> careful\n\n\
                  1. one\n2. two\n   - nested *bullet*\n\nBreak.\n\n5. five\n\n- [x] done\n- [ ] todo\n\n\
                  | A | B |\n|:--|--:|\n| 1 | **2** |\n| | |\n\n---\n\n\
                  ```rust\nfn main() {\n\tlet  x = 1;\n}\n```\n\n\
                  Note[^n] and missing[^zz].\n\n[^n]: The *note*.\n\n<div>raw <b>html</b></div>\n\nline<br>break\n";
        let xml = content_of(md);
        assert_well_formed(&xml);
        assert!(xml.contains("<text:h text:style-name=\"Heading_20_1\" text:outline-level=\"1\">Title</text:h>"));
        assert!(xml.contains("text:style-name=\"T1\">bold<"));
        assert!(xml.contains("text:style-name=\"T2\">italic<"));
        assert!(xml.contains("text:style-name=\"T4\">gone<"));
        assert!(xml.contains("co <text:s text:c=\"1\"/>de"));
        assert!(xml.contains("xlink:href=\"https://x.y?a=1&amp;b=2\""));
        assert!(xml.contains("Quote_2"));
        assert!(xml.contains(">Warning<"));
        assert!(xml.contains("text:start-value=\"5\""));
        assert!(xml.contains("☑ done") && xml.contains("☐ todo"));
        assert!(xml.contains("<text:list text:style-name=\"L_checks\">"), "task lists use the checklist style");
        assert!(xml.contains("<text:list text:style-name=\"L_bullet\">"), "nested plain bullets keep bullets");
        assert!(xml.contains("table:number-columns-repeated=\"2\""));
        assert!(xml.contains("CellH_L") && xml.contains("Cell_R"));
        assert!(xml.contains("Horizontal_20_Line"));
        assert!(xml.contains("<text:tab/>let <text:s text:c=\"1\"/>x"));
        assert!(xml.contains("<text:note-citation>1</text:note-citation>"));
        assert!(xml.contains("missing[^zz]"), "undefined footnotes stay as literal text");
        assert!(xml.contains("raw html"));
        assert!(xml.contains("line<text:line-break/>break"));
        assert!(!xml.contains(FN_START) && !xml.contains(FN_END));
    }

    #[test]
    fn nested_inline_styles_survive_the_inner_close() {
        for (markdown, style) in [
            ("**outer __inner__ tail** plain", BOLD),
            ("*outer _inner_ tail* plain", ITALIC),
            ("~~outer ~inner~ tail~~ plain", STRIKE),
        ] {
            let xml = content_of(markdown);
            assert!(xml.contains(&format!("text:style-name=\"T{style}\"> tail</text:span> plain")), "{xml}");
        }
        let xml = content_of("> # **inner** heading tail");
        assert!(xml.contains("text:style-name=\"T1\"> heading tail</text:span>"));
    }

    #[test]
    fn strips_invalid_xml_characters() {
        let xml = content_of("bad \u{1} chars \u{2} here");
        assert_well_formed(&xml);
        assert!(xml.contains("bad  chars  here"));
    }

    #[test]
    fn empty_document_is_valid() {
        assert_well_formed(&content_of(""));
    }

    #[test]
    fn embeds_images_and_falls_back_to_alt_text() {
        let mut png = Vec::new();
        image::RgbaImage::new(192, 96)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let resolve = move |url: &str| (url == "pic.png").then(|| png.clone());
        let odt =
            markdown_to_odt("![A picture](pic.png) and ![remote](https://x/y.png)", "T", PaperSize::A4, &resolve).unwrap();
        let mut archive = unzip(&odt);
        let content = read(&mut archive, "content.xml");
        assert_well_formed(&content);
        assert!(content.contains("xlink:href=\"Pictures/image1.png\""));
        assert!(content.contains("svg:width=\"5.080cm\" svg:height=\"2.540cm\""));
        assert!(content.contains("[remote]"));
        assert!(read(&mut archive, "META-INF/manifest.xml").contains("Pictures/image1.png"));
        assert!(archive.by_name("Pictures/image1.png").is_ok());
    }

    #[test]
    fn preserves_leading_spaces_in_code() {
        assert_eq!(escape_preserving_spaces("  a  b"), "<text:s text:c=\"2\"/>a <text:s text:c=\"1\"/>b");
        assert_eq!(escape_preserving_spaces("a<b"), "a&lt;b");
    }
}
