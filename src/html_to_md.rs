//! Paste from web pages, Word and Google Docs: the HTML on the clipboard, turned into Markdown.
//!
//! Keeps what Markdown can express: headings, paragraphs and line breaks, bold, italic,
//! strikethrough and code (also when given as inline styles, as Google Docs does), links,
//! images, lists (including Word's "paragraphs that look like list items"), task lists, quotes,
//! code blocks, tables and rules. Fonts, colours and sizes are dropped. Tables used only for
//! layout (one column, as in many e-mails) are unwrapped.

use ego_tree::NodeRef;
use scraper::node::Element;
use scraper::{Html, Node};

/// Marks a hard line break (`<br>`) until paragraphs are finished.
const BREAK: &str = "\u{1}";
const MAX_DEPTH: usize = 128;

/// Convert pasted HTML to Markdown if that keeps something the plain text would lose
/// (headings, emphasis, links, lists, tables…). `None` means: paste the plain text.
pub fn convert_paste(html: &str, plain: &str) -> Option<String> {
    let doc = Html::parse_fragment(html);
    if is_code_editor(&doc) {
        return None;
    }
    let md = convert(&doc);
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!md.trim().is_empty() && squash(&md) != squash(plain)).then_some(md)
}

/// Convert an HTML fragment to Markdown.
#[cfg(test)]
fn to_markdown(html: &str) -> String {
    convert(&Html::parse_fragment(html))
}

fn convert(doc: &Html) -> String {
    let mut blocks = Vec::new();
    collect_blocks(doc.tree.root(), Style::default(), 0, &mut blocks);
    blocks.join("\n\n")
}

/// Text copied from a code editor (VS Code, JetBrains IDEs…) comes as coloured, preformatted
/// HTML: the plain text is what the user wants then.
fn is_code_editor(doc: &Html) -> bool {
    let mut any = false;
    for node in doc.tree.root().descendants() {
        let Node::Text(t) = node.value() else { continue };
        if t.text.trim().is_empty() || node.ancestors().filter_map(element).any(skipped) {
            continue; // not visible text (e.g. the CSS in a <style>)
        }
        any = true;
        let preformatted = node.ancestors().filter_map(element).any(|el| {
            el.name() == "pre" || css(el, "white-space").is_some_and(|w| w.starts_with("pre"))
        });
        if !preformatted {
            return false;
        }
    }
    any
}

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
}

fn element(node: NodeRef<'_, Node>) -> Option<&Element> {
    match node.value() {
        Node::Element(el) => Some(el),
        _ => None,
    }
}

/// The value of a CSS property in the element's `style` attribute (lowercase).
fn css(el: &Element, property: &str) -> Option<String> {
    el.attr("style")?.split(';').find_map(|decl| {
        let (name, value) = decl.split_once(':')?;
        (name.trim().eq_ignore_ascii_case(property)).then(|| value.trim().to_ascii_lowercase())
    })
}

/// The style inside `el`, given the style around it.
fn apply(mut style: Style, el: &Element) -> Style {
    match el.name() {
        "b" | "strong" => style.bold = true,
        "i" | "em" | "cite" | "dfn" | "var" => style.italic = true,
        "s" | "strike" | "del" => style.strike = true,
        _ => {}
    }
    // Inline styles win: Google Docs wraps everything in <b style="font-weight:normal">.
    if let Some(weight) = css(el, "font-weight") {
        style.bold = matches!(weight.as_str(), "bold" | "bolder" | "600" | "700" | "800" | "900");
    }
    if let Some(font_style) = css(el, "font-style") {
        style.italic = font_style == "italic" || font_style == "oblique";
    }
    let decoration = css(el, "text-decoration").or_else(|| css(el, "text-decoration-line"));
    if decoration.is_some_and(|d| d.contains("line-through")) {
        style.strike = true;
    }
    style
}

fn is_monospace(el: &Element) -> bool {
    css(el, "font-family").is_some_and(|f| {
        let first = f.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']);
        ["monospace", "consolas", "courier new", "courier", "menlo", "monaco", "source code pro", "roboto mono", "fira code", "cascadia code", "cascadia mono", "jetbrains mono"]
            .contains(&first)
    })
}

/// Elements whose content is never pasted.
fn skipped(el: &Element) -> bool {
    matches!(
        el.name(),
        "head" | "style" | "script" | "title" | "meta" | "link" | "template" | "noscript" | "button" | "select" | "option" | "iframe" | "object" | "svg"
    ) || css(el, "display").is_some_and(|d| d == "none")
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address" | "article" | "aside" | "blockquote" | "body" | "center" | "dd" | "details" | "dialog" | "dir" | "div" | "dl" | "dt"
            | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header"
            | "hgroup" | "hr" | "html" | "li" | "main" | "menu" | "nav" | "ol" | "p" | "pre" | "section" | "summary"
            | "table" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" | "ul"
    )
}

fn has_block_descendant(node: NodeRef<'_, Node>) -> bool {
    node.descendants().skip(1).filter_map(element).any(|el| is_block(el.name()))
}

// ---------------------------------------------------------------------------
// Inline content
// ---------------------------------------------------------------------------

/// A piece of inline content: plain text (escaped when rendered) or ready-made Markdown.
struct Run {
    text: String,
    style: Style,
    markdown: bool,
}

fn text_run(text: &str, style: Style) -> Run {
    Run { text: text.to_owned(), style, markdown: false }
}

fn markdown_run(text: String, style: Style) -> Run {
    Run { text, style, markdown: true }
}

/// Word's list bullets/numbers (`<span style='mso-list:Ignore'>`): not part of the text.
fn is_word_marker(el: &Element) -> bool {
    css(el, "mso-list").is_some_and(|v| v == "ignore")
}

fn inline_runs(node: NodeRef<'_, Node>, style: Style, depth: usize, runs: &mut Vec<Run>) {
    if depth > MAX_DEPTH {
        return;
    }
    let el = match node.value() {
        Node::Text(t) => {
            runs.push(text_run(&t.text, style));
            return;
        }
        Node::Element(el) => el,
        _ => return,
    };
    if skipped(el) || is_word_marker(el) {
        return;
    }
    let style = apply(style, el);
    match el.name() {
        "br" => runs.push(markdown_run(BREAK.to_owned(), style)),
        "img" => {
            if let Some(md) = image(el) {
                runs.push(markdown_run(md, style));
            }
        }
        "input" => {} // task-list checkboxes are handled by list items
        "a" if el.attr("href").is_some_and(|h| is_link_target(h.trim())) => {
            let href = el.attr("href").unwrap_or("").trim();
            let mut inner = Vec::new();
            for child in node.children() {
                inline_runs(child, Style::default(), depth + 1, &mut inner);
            }
            let text = render_runs(&inner, true);
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            let md = if is_autolink_url(href) && (text == href || text == escape_text(href)) {
                format!("<{href}>")
            } else {
                format!("[{text}]({})", link_destination(href))
            };
            runs.push(markdown_run(md, style));
        }
        "code" | "kbd" | "samp" | "tt" => code_run(node, style, depth, runs),
        _ if is_monospace(el) => code_run(node, style, depth, runs),
        _ => {
            for child in node.children() {
                inline_runs(child, style, depth + 1, runs);
            }
        }
    }
}

fn code_run(node: NodeRef<'_, Node>, style: Style, depth: usize, runs: &mut Vec<Run>) {
    let text = raw_text(node, depth).replace('\n', " ");
    if !text.trim().is_empty() {
        runs.push(markdown_run(code_span(&text), style));
    }
}

fn is_autolink_url(url: &str) -> bool {
    if url.chars().any(|c| c.is_whitespace() || matches!(c, '<' | '>')) {
        return false;
    }
    let Some((scheme, _)) = url.split_once(':') else { return false };
    (2..=32).contains(&scheme.len())
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn is_link_target(href: &str) -> bool {
    !href.is_empty() && !href.starts_with('#') && !href.to_ascii_lowercase().starts_with("javascript:")
}

fn link_destination(url: &str) -> String {
    if url.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.to_owned()
    }
}

fn image(el: &Element) -> Option<String> {
    let alt = el.attr("alt").unwrap_or("").trim().replace(['[', ']', '\n'], "");
    let src = el.attr("src").unwrap_or("").trim();
    // Embedded data, blob URLs and Office's temporary clipboard files can't be linked.
    let lower = src.to_ascii_lowercase();
    if src.is_empty() || lower.starts_with("data:") || lower.starts_with("blob:") || lower.starts_with("file:") {
        return (!alt.is_empty()).then(|| escape_text(&alt));
    }
    Some(format!("![{alt}]({})", link_destination(src)))
}

/// `code` with enough backticks around it.
fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') || (text.starts_with(' ') && text.ends_with(' ')) {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// Text content as is (for code), with `<br>` and block ends as newlines.
fn raw_text(node: NodeRef<'_, Node>, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return String::new();
    }
    let mut out = String::new();
    for child in node.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&t.text.replace('\u{a0}', " ")),
            Node::Element(el) if el.name() == "br" => out.push('\n'),
            Node::Element(el) if !skipped(el) => {
                out.push_str(&raw_text(child, depth + 1));
                if is_block(el.name()) && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    out
}

/// Escape characters that would otherwise be read as Markdown.
fn escape_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let next = chars.get(i + 1).copied();
        let escape = match c {
            '\\' | '*' | '`' | '[' | ']' => true,
            // Underscores inside words are never emphasis.
            '_' => !(prev.is_some_and(char::is_alphanumeric) && next.is_some_and(char::is_alphanumeric)),
            '<' => next.is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, '/' | '!' | '?')),
            '~' => next == Some('~'),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Render runs, merging neighbours with the same style so there are no `**a****b**`.
fn render_runs(runs: &[Run], flatten_breaks: bool) -> String {
    let mut out = String::new();
    let mut i = 0;
    let mut after_space = true;
    while i < runs.len() {
        let style = runs[i].style;
        let mut core = String::new();
        while i < runs.len() && runs[i].style == style {
            let run = &runs[i];
            let plain = if !run.markdown {
                Some(run.text.as_str())
            } else if flatten_breaks && run.text == BREAK {
                Some(" ")
            } else {
                None
            };
            if let Some(text) = plain {
                let mut spaced = String::with_capacity(text.len());
                for c in text.chars() {
                    if c.is_whitespace() {
                        if !after_space {
                            spaced.push(' ');
                        }
                        after_space = true;
                    } else {
                        spaced.push(c);
                        after_space = false;
                    }
                }
                core.push_str(&escape_text(&spaced));
            } else {
                core.push_str(&run.text);
                after_space = run.text == BREAK;
            }
            i += 1;
        }
        out.push_str(&emphasize(&core, style));
    }
    out
}

fn emphasize(core: &str, style: Style) -> String {
    let inner = core.trim_matches(' ');
    if style == Style::default() || inner.is_empty() || inner == BREAK {
        return core.to_owned();
    }
    let lead = &core[..core.len() - core.trim_start_matches(' ').len()];
    let trail = &core[core.trim_end_matches(' ').len()..];
    let mut open = String::new();
    if style.bold {
        open.push_str("**");
    }
    if style.italic {
        open.push('*');
    }
    if style.strike {
        open.push_str("~~");
    }
    let close: String = open.chars().rev().collect();
    format!("{lead}{open}{inner}{close}{trail}")
}

/// Finish a paragraph: turn breaks into Markdown hard breaks and escape
/// line starts that would read as headings, quotes or list items.
fn paragraph(runs: &[Run]) -> String {
    let text = render_runs(runs, false);
    let lines: Vec<String> = text
        .split(BREAK)
        .map(|l| escape_line_start(l.trim()))
        .collect();
    // Drop empty lines at the start and end (e.g. a trailing <br>).
    let first = lines.iter().position(|l| !l.is_empty());
    let last = lines.iter().rposition(|l| !l.is_empty());
    match (first, last) {
        (Some(a), Some(b)) => lines[a..=b].join("\\\n"),
        _ => String::new(),
    }
}

fn escape_line_start(line: &str) -> String {
    let mut chars = line.chars();
    let first = chars.next();
    let second = chars.next();
    let needs = match first {
        Some('#' | '>') => true,
        Some('-' | '+') => second == Some(' ') || second.is_none(),
        Some(c) if c.is_ascii_digit() => {
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            let rest = &line[digits..];
            (rest.starts_with(". ") || rest.starts_with(") ")) && digits <= 9
        }
        _ => false,
    };
    if !needs {
        return line.to_owned();
    }
    if first.is_some_and(|c| c.is_ascii_digit()) {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    format!("\\{line}")
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

/// A Word list paragraph (`style="mso-list:l0 level2 lfo1"`).
struct WordItem {
    level: usize,
    ordered: bool,
    text: String,
}

fn word_list_item(node: NodeRef<'_, Node>, style: Style) -> Option<WordItem> {
    let el = element(node)?;
    if el.name() != "p" {
        return None;
    }
    let list = css(el, "mso-list")?;
    if list == "ignore" {
        return None;
    }
    let level = list
        .split_whitespace()
        .find_map(|part| part.strip_prefix("level")?.parse().ok())
        .unwrap_or(1usize)
        .max(1);
    let marker: String = node
        .descendants()
        .find(|n| element(*n).is_some_and(is_word_marker))
        .map(|n| raw_text(n, 0).replace('\u{a0}', " ").trim().to_owned())
        .unwrap_or_default();
    let ordered = {
        let m = marker.trim_start_matches(['(', '[']).trim_end_matches(['.', ')', ']']);
        marker.len() > m.len() && !m.is_empty() && (m.chars().all(|c| c.is_ascii_digit()) || m.chars().all(|c| c.is_ascii_alphabetic()))
    };
    let mut runs = Vec::new();
    for child in node.children() {
        inline_runs(child, apply(style, el), 0, &mut runs);
    }
    Some(WordItem { level, ordered, text: paragraph(&runs) })
}

fn flush_word_list(items: &mut Vec<WordItem>, out: &mut Vec<String>) {
    if items.is_empty() {
        return;
    }
    // Content columns of the open levels, and numbering per level.
    let mut columns: Vec<usize> = Vec::new();
    let mut numbers: Vec<u32> = Vec::new();
    let mut lines = Vec::new();
    for item in items.drain(..) {
        let depth = (item.level - 1).min(columns.len());
        columns.truncate(depth);
        numbers.truncate(depth + 1);
        numbers.resize(depth + 1, 0);
        numbers[depth] += 1;
        let indent = columns.last().copied().unwrap_or(0);
        let marker = if item.ordered { format!("{}. ", numbers[depth]) } else { "- ".to_owned() };
        columns.push(indent + marker.len());
        let pad = " ".repeat(indent + marker.len());
        let text = item.text.replace('\n', &format!("\n{pad}"));
        lines.push(format!("{}{marker}{text}", " ".repeat(indent)).trim_end().to_owned());
    }
    out.push(lines.join("\n"));
}

/// Walk the children of `node`, turning runs of inline content into paragraphs and block
/// elements into their Markdown.
fn collect_blocks(node: NodeRef<'_, Node>, style: Style, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_DEPTH {
        return;
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut word_list: Vec<WordItem> = Vec::new();
    let flush_paragraph = |runs: &mut Vec<Run>, word_list: &mut Vec<WordItem>, out: &mut Vec<String>| {
        let p = paragraph(runs);
        runs.clear();
        if !p.is_empty() {
            flush_word_list(word_list, out);
            out.push(p);
        }
    };
    for child in node.children() {
        match child.value() {
            Node::Text(t) => runs.push(text_run(&t.text, style)),
            Node::Element(el) => {
                if skipped(el) {
                    continue;
                }
                if let Some(item) = word_list_item(child, style) {
                    flush_paragraph(&mut runs, &mut word_list, out);
                    word_list.push(item);
                } else if is_block(el.name()) || has_block_descendant(child) {
                    flush_paragraph(&mut runs, &mut word_list, out);
                    flush_word_list(&mut word_list, out);
                    block(child, el, apply(style, el), depth + 1, out);
                } else {
                    inline_runs(child, style, depth + 1, &mut runs);
                }
            }
            _ => {}
        }
    }
    flush_paragraph(&mut runs, &mut word_list, out);
    flush_word_list(&mut word_list, out);
}

fn block(node: NodeRef<'_, Node>, el: &Element, style: Style, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_DEPTH {
        return;
    }
    let name = el.name();
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => heading(node, name[1..].parse().unwrap_or(1), style, depth, out),
        "p" if el.classes().any(|c| c.eq_ignore_ascii_case("MsoTitle")) => heading(node, 1, style, depth, out),
        "pre" => out.push(code_block(node, el, depth)),
        "ul" | "ol" | "menu" | "dir" => {
            let list = list(node, el, style, depth);
            if !list.is_empty() {
                out.push(list);
            }
        }
        "li" => out.push(list_item(node, "- ", style, depth)),
        "blockquote" => {
            let mut inner = Vec::new();
            collect_blocks(node, style, depth + 1, &mut inner);
            if !inner.is_empty() {
                let quoted: Vec<String> = inner
                    .join("\n\n")
                    .lines()
                    .map(|l| if l.is_empty() { ">".to_owned() } else { format!("> {l}") })
                    .collect();
                out.push(quoted.join("\n"));
            }
        }
        "table" => table(node, style, depth, out),
        "hr" => out.push("---".to_owned()),
        "dt" => {
            let bold = Style { bold: true, ..style };
            collect_blocks(node, bold, depth + 1, out);
        }
        _ => collect_blocks(node, style, depth + 1, out),
    }
}

fn heading(node: NodeRef<'_, Node>, level: usize, style: Style, depth: usize, out: &mut Vec<String>) {
    let mut runs = Vec::new();
    for child in node.children() {
        // Headings are bold anyway: don't add ** around them.
        inline_runs(child, Style { bold: false, ..style }, depth + 1, &mut runs);
    }
    for run in &mut runs {
        run.style.bold = false;
    }
    let text = paragraph(&runs).replace("\\\n", " ");
    let text = text.trim_start_matches('\\').trim();
    if !text.is_empty() {
        out.push(format!("{} {text}", "#".repeat(level.clamp(1, 6))));
    }
}

fn code_block(node: NodeRef<'_, Node>, el: &Element, depth: usize) -> String {
    let text = raw_text(node, depth);
    let language = std::iter::once(el)
        .chain(node.children().filter_map(element).filter(|c| c.name() == "code"))
        .flat_map(Element::classes)
        .find_map(|c| {
            c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-")).or_else(|| c.strip_prefix("highlight-source-"))
        })
        .unwrap_or("");
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let end = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    format!("{fence}{language}\n{text}{end}{fence}")
}

fn list(node: NodeRef<'_, Node>, el: &Element, style: Style, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return String::new();
    }
    let ordered = el.name() == "ol";
    let mut number: u64 = el.attr("start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
    let mut items: Vec<String> = Vec::new();
    for child in node.children() {
        let Some(child_el) = element(child) else { continue };
        match child_el.name() {
            "li" => {
                let marker = if ordered { format!("{number}. ") } else { "- ".to_owned() };
                number = number.saturating_add(1);
                items.push(list_item(child, &marker, apply(style, child_el), depth + 1));
            }
            // A list directly inside a list (Google Docs does this): nest it under the item before.
            "ul" | "ol" => {
                let nested = list(child, child_el, style, depth + 1);
                if nested.is_empty() {
                    continue;
                }
                match items.last_mut() {
                    Some(last) => {
                        let width = last.chars().take_while(|c| *c != ' ').count() + 1;
                        last.push('\n');
                        last.push_str(&indent(&nested, width));
                    }
                    None => items.push(nested),
                }
            }
            _ => {}
        }
    }
    items.join("\n")
}

fn indent(text: &str, width: usize) -> String {
    let pad = " ".repeat(width);
    text.lines().map(|l| if l.is_empty() { String::new() } else { format!("{pad}{l}") }).collect::<Vec<_>>().join("\n")
}

fn is_list_block(block: &str) -> bool {
    block.starts_with("- ") || {
        let digits = block.chars().take_while(char::is_ascii_digit).count();
        digits > 0 && block[digits..].starts_with(". ")
    }
}

fn list_item(node: NodeRef<'_, Node>, marker: &str, style: Style, depth: usize) -> String {
    let task = node
        .descendants()
        .filter(|n| {
            n.ancestors()
                .find(|a| element(*a).is_some_and(|el| el.name() == "li"))
                .is_some_and(|parent| parent.id() == node.id())
        })
        .filter_map(element)
        .find(|el| el.name() == "input" && el.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")))
        .map(|el| el.attr("checked").is_some());
    let mut blocks = Vec::new();
    collect_blocks(node, style, depth + 1, &mut blocks);
    let mut body = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            // Tight: a nested list right below the item text; otherwise separate paragraphs.
            body.push_str(if is_list_block(b) { "\n" } else { "\n\n" });
        }
        body.push_str(b);
    }
    let checkbox = match task {
        Some(true) => "[x] ",
        Some(false) => "[ ] ",
        None => "",
    };
    let mut lines = body.lines();
    let mut out = format!("{marker}{checkbox}{}", lines.next().unwrap_or(""));
    let rest = indent(&lines.collect::<Vec<_>>().join("\n"), marker.len());
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(&rest);
    }
    out.trim_end().to_owned()
}

/// A table row: its cells (each as Markdown blocks) and whether it is a header row.
type Row = (Vec<Vec<String>>, bool);

fn collect_rows(node: NodeRef<'_, Node>, style: Style, header: bool, depth: usize, rows: &mut Vec<Row>) {
    if depth > MAX_DEPTH {
        return;
    }
    for child in node.children() {
        let Some(el) = element(child) else { continue };
        match el.name() {
            "thead" => collect_rows(child, style, true, depth + 1, rows),
            "tbody" | "tfoot" => collect_rows(child, style, header, depth + 1, rows),
            "tr" => {
                let mut cells = Vec::new();
                let mut all_th = true;
                for cell in child.children() {
                    let Some(cell_el) = element(cell) else { continue };
                    if !matches!(cell_el.name(), "td" | "th") {
                        continue;
                    }
                    all_th &= cell_el.name() == "th";
                    let mut blocks = Vec::new();
                    collect_blocks(cell, apply(style, cell_el), depth + 1, &mut blocks);
                    cells.push(blocks);
                }
                if !cells.is_empty() {
                    rows.push((cells, header || all_th));
                }
            }
            _ => {}
        }
    }
}

fn table(node: NodeRef<'_, Node>, style: Style, depth: usize, out: &mut Vec<String>) {
    let mut rows = Vec::new();
    collect_rows(node, style, false, depth + 1, &mut rows);
    let columns = rows.iter().map(|(cells, _)| cells.len()).max().unwrap_or(0);
    if columns <= 1 {
        // A layout table (e-mails, old web pages): just its content.
        for (cells, _) in rows {
            out.extend(cells.into_iter().flatten());
        }
        return;
    }
    let cell_text = |blocks: &[String]| {
        blocks.join("<br>").replace("\\\n", "<br>").replace('\n', "<br>").replace('|', "\\|")
    };
    // The header is the first header row (or the first row).
    let header_index = rows.iter().position(|(_, h)| *h).unwrap_or(0);
    let header = rows.remove(header_index);
    let line = |cells: &[Vec<String>]| {
        let mut texts: Vec<String> = cells.iter().map(|c| cell_text(c)).collect();
        texts.resize(columns, String::new());
        format!("| {} |", texts.join(" | "))
    };
    let mut lines = vec![line(&header.0), format!("|{}", " --- |".repeat(columns))];
    lines.extend(rows.iter().map(|(cells, _)| line(cells)));
    out.push(lines.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(html: &str) -> String {
        to_markdown(html)
    }

    #[test]
    fn inline_formatting() {
        assert_eq!(md("Plain <b>bold</b>, <i>italic</i>, <s>gone</s> and <code>x = 1</code>."), "Plain **bold**, *italic*, ~~gone~~ and `x = 1`.");
        assert_eq!(md("<strong><em>both</em></strong>"), "***both***");
        assert_eq!(md("<b>a</b><b>b</b>"), "**ab**", "neighbouring runs merge");
        assert_eq!(md("<b>bold </b>text"), "**bold** text", "spaces move outside the markers");
    }

    #[test]
    fn google_docs_styles() {
        let html = r#"<meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-1"><p dir="ltr"><span style="font-weight:400;">Normal </span><span style="font-weight:700;">bold</span><span style="font-style:italic;"> italic</span></p><p><span style="font-family:'Courier New',monospace;">code()</span></p></b>"#;
        assert_eq!(md(html), "Normal **bold** *italic*\n\n`code()`");
    }

    #[test]
    fn headings_paragraphs_and_breaks() {
        assert_eq!(md("<h1>Title</h1><p>One</p><p>Two<br>lines</p><h3><b>Bold</b> heading</h3>"), "# Title\n\nOne\n\nTwo\\\nlines\n\n### Bold heading");
        assert_eq!(md("<p>Trailing break<br></p>"), "Trailing break");
        assert_eq!(md("<div>A</div><div>B</div>"), "A\n\nB");
    }

    #[test]
    fn whitespace_is_collapsed() {
        assert_eq!(md("<p>  lots   of\n   space&nbsp;here  </p>"), "lots of space here");
        assert_eq!(md("<p>  one  <b>  two  </b>  three <br>  <i> four </i>  </p>"), "one **two** three\\\n*four*");
    }

    #[test]
    fn inline_markdown_preserves_code_and_destination_spaces() {
        assert_eq!(
            md(r#"<p>Use  <code>  a  b  </code>  or  <a href="two  spaces.md">read <br>  this  <code>x  y</code></a>.</p>"#),
            "Use `   a  b   ` or [read this `x  y`](<two  spaces.md>)."
        );
    }

    #[test]
    fn links_and_images() {
        assert_eq!(md(r#"See <a href="https://example.com/a">the docs</a>."#), "See [the docs](https://example.com/a).");
        assert_eq!(md(r#"<a href="https://example.com">https://example.com</a>"#), "<https://example.com>");
        assert_eq!(md(r#"<a href="https://x.example/a b">x</a>"#), "[x](<https://x.example/a b>)");
        assert_eq!(md(r##"<a href="#top">Back</a> <a href="javascript:void(0)">Click</a>"##), "Back Click");
        assert_eq!(md(r#"<img src="https://x.example/cat.png" alt="A cat">"#), "![A cat](https://x.example/cat.png)");
        assert_eq!(md(r#"<img src="data:image/png;base64,AAAA" alt="inline">"#), "inline", "embedded data is dropped");
        assert_eq!(md(r#"<a href="https://x.example"><b>bold link</b></a>"#), "[**bold link**](https://x.example)");
    }

    #[test]
    fn lists() {
        assert_eq!(md("<ul><li>One</li><li>Two<ul><li>Nested</li></ul></li></ul>"), "- One\n- Two\n  - Nested");
        assert_eq!(md(r#"<ol start="3"><li>c</li><li>d<ol><li>x</li></ol></li></ol>"#), "3. c\n4. d\n   1. x");
        assert_eq!(md(r#"<ul><li><input type="checkbox" checked> done</li><li><input type="checkbox"> open</li></ul>"#), "- [x] done\n- [ ] open");
        assert_eq!(md("<ul><li><p>Para one</p><p>Para two</p></li></ul>"), "- Para one\n\n  Para two");
        // Google Docs puts nested lists directly inside the list.
        assert_eq!(md("<ul><li>a</li><ul><li>b</li></ul><li>c</li></ul>"), "- a\n  - b\n- c");
    }

    #[test]
    fn word_lists() {
        let html = r#"
<p class=MsoNormal>Shopping:</p>
<p class=MsoListParagraphCxSpFirst style='text-indent:-18.0pt;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='font-family:Symbol;mso-list:Ignore'>·<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp; </span></span><![endif]>Milk</p>
<p class=MsoListParagraphCxSpMiddle style='margin-left:72.0pt;mso-list:l0 level2 lfo1'><![if !supportLists]><span style='font-family:"Courier New";mso-list:Ignore'>o<span>&nbsp;&nbsp; </span></span><![endif]>Oat</p>
<p class=MsoListParagraphCxSpLast style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>·<span>&nbsp;</span></span><![endif]><b>Bread</b></p>
<p class=MsoNormal>Steps:</p>
<p class=MsoListParagraph style='mso-list:l1 level1 lfo2'><span style='mso-list:Ignore'>1.<span>&nbsp;</span></span>First</p>
<p class=MsoListParagraph style='mso-list:l1 level1 lfo2'><span style='mso-list:Ignore'>2.<span>&nbsp;</span></span>Second</p>
"#;
        assert_eq!(md(html), "Shopping:\n\n- Milk\n  - Oat\n- **Bread**\n\nSteps:\n\n1. First\n2. Second");
    }

    #[test]
    fn word_title_and_formatting() {
        let html = "<p class=MsoTitle>Report<o:p></o:p></p><p class=MsoNormal><b><span lang=EN-US>Bold</span></b> and <i>italic</i><o:p></o:p></p>";
        assert_eq!(md(html), "# Report\n\n**Bold** and *italic*");
    }

    #[test]
    fn quotes_rules_and_code_blocks() {
        assert_eq!(md("<blockquote><p>Quoted</p><p>Two</p></blockquote>"), "> Quoted\n>\n> Two");
        assert_eq!(md("<p>A</p><hr><p>B</p>"), "A\n\n---\n\nB");
        assert_eq!(
            md(r#"<pre><code class="language-rust">fn main() {
    println!("hi");
}
</code></pre>"#),
            "```rust\nfn main() {\n    println!(\"hi\");\n}\n```"
        );
        assert_eq!(md("<pre>has ``` inside</pre>"), "````\nhas ``` inside\n````");
        assert_eq!(md("<code>a`b</code>"), "``a`b``");
    }

    #[test]
    fn mixed_html_paste_preserves_preformatted_whitespace() {
        let html = "<p>Example:</p><pre><code>\n  first  \n\n\nlast\t\n\n</code></pre><p>Done.</p>";
        assert_eq!(md(html), "Example:\n\n```\n\n  first  \n\n\nlast\t\n\n```\n\nDone.");
    }

    #[test]
    fn tables() {
        let html = "<table><thead><tr><th>Name</th><th>Score</th></tr></thead><tbody><tr><td>Ann</td><td><b>9</b></td></tr><tr><td>Bo | Cy</td></tr></tbody></table>";
        assert_eq!(md(html), "| Name | Score |\n| --- | --- |\n| Ann | **9** |\n| Bo \\| Cy |  |");
        // Without <th>, the first row is the header.
        assert_eq!(md("<table><tr><td>a</td><td>b</td></tr><tr><td>1</td><td>2</td></tr></table>"), "| a | b |\n| --- | --- |\n| 1 | 2 |");
    }

    #[test]
    fn layout_tables_are_unwrapped() {
        assert_eq!(md("<table><tr><td><h2>Newsletter</h2><p>Hello</p></td></tr><tr><td>Bye</td></tr></table>"), "## Newsletter\n\nHello\n\nBye");
    }

    #[test]
    fn markdown_characters_in_text_are_escaped() {
        assert_eq!(md("<p>2 * 3 = 6, [note], `tick`, snake_case and _under_</p>"), "2 \\* 3 = 6, \\[note\\], \\`tick\\`, snake_case and \\_under\\_");
        assert_eq!(md("<p># not a heading</p><p>- not a list</p><p>1. not a list</p><p>&lt;div&gt; tag</p>"), "\\# not a heading\n\n\\- not a list\n\n1\\. not a list\n\n\\<div> tag");
    }

    #[test]
    fn hidden_and_irrelevant_content_is_dropped() {
        assert_eq!(md("<style>p{color:red}</style><script>alert(1)</script><p>Visible</p><p style='display:none'>Hidden</p>"), "Visible");
    }

    #[test]
    fn when_to_use_the_html() {
        // Plain text with nothing extra: paste it as it is (auto-format can still help).
        assert_eq!(convert_paste("<span>Just words</span>", "Just words"), None);
        // Formatting or links that the plain text would lose: use the Markdown.
        assert_eq!(convert_paste("<b>Hi</b> there", "Hi there").as_deref(), Some("**Hi** there"));
        assert!(convert_paste("<h1>Title</h1><p>Text</p>", "Title\nText").is_some());
        // Code editors (VS Code, JetBrains) copy coloured preformatted HTML: use the plain text.
        let vscode = r#"<div style="color: #d4d4d4;font-family: Consolas;white-space: pre;"><div><span style="color: #569cd6;">fn</span> main() {}</div></div>"#;
        assert_eq!(convert_paste(vscode, "fn main() {}"), None);
        let jetbrains = "<html><head><style>.s0 { color: #cf8e6d;}</style></head><body><pre><span class=\"s0\">fn </span>main() {}</pre></body></html>";
        assert_eq!(convert_paste(jetbrains, "fn main() {}"), None);
        assert_eq!(convert_paste("", "x"), None);
    }

    #[test]
    fn whole_web_page_fragment() {
        let html = r#"<html><body><!--StartFragment--><h2 id="install">Install</h2><p>Run <code>cargo install</code>, then see the <a href="https://docs.example/guide">guide</a>:</p><ol><li>Download</li><li>Unpack</li></ol><!--EndFragment--></body></html>"#;
        assert_eq!(
            md(html),
            "## Install\n\nRun `cargo install`, then see the [guide](https://docs.example/guide):\n\n1. Download\n2. Unpack"
        );
    }

    #[test]
    fn relative_links_and_extreme_ol_start_and_deep_nesting_are_safe() {
        assert_eq!(md(r#"<a href="plan.md">plan.md</a>"#), "[plan.md](plan.md)");
        assert_eq!(md(r#"<a href="c:foo">c:foo</a>"#), "[c:foo](c:foo)");
        assert_eq!(md(r#"<a href="https://example.com/a b">https://example.com/a b</a>"#), "[https://example.com/a b](<https://example.com/a b>)");
        assert_eq!(md("<ul><li>a<ul></ul></li></ul>"), "- a");
        assert_eq!(md(r#"<ol start="18446744073709551615"><li>a</li><li>b</li></ol>"#), "18446744073709551615. a\n18446744073709551615. b");
        let deep = format!("{}hi{}", "<div>".repeat(300), "</div>".repeat(300));
        let _ = md(&deep);
    }
}
