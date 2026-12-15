//! Markdown -> HTML conversion used for printing, HTML export, "Copy as HTML" and "Copy
//! Formatted".

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

/// The Markdown extensions dotMDpad enables everywhere (GitHub-flavoured style).
pub fn markdown_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_GFM
}

/// Render Markdown to a sanitized HTML fragment.
pub fn markdown_to_html(markdown: &str) -> String {
    let events = sanitize_events(Parser::new_ext(markdown, markdown_options()));
    let mut out = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    out
}

/// Filter out raw HTML, unsafe link/image URLs and raw heading attributes from a Markdown
/// event stream so untrusted documents cannot inject scripts, event handlers, frames or
/// arbitrary local file references.
fn sanitize_events<'a>(events: impl Iterator<Item = Event<'a>> + 'a) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut link_stack: Vec<bool> = Vec::new();
    let mut image_stack: Vec<bool> = Vec::new();
    for event in events {
        match event {
            Event::Start(Tag::HtmlBlock) | Event::End(TagEnd::HtmlBlock) => {}
            Event::Html(raw) | Event::InlineHtml(raw) => {
                if is_br_tag(&raw) {
                    out.push(Event::HardBreak);
                }
            }
            Event::Start(Tag::Heading { level, id, classes, .. }) => {
                // Drop raw key=value heading attributes (e.g. `onclick=...`, `style=...`).
                out.push(Event::Start(Tag::Heading { level, id, classes, attrs: Vec::new() }));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                if is_safe_link_url(&dest_url) {
                    link_stack.push(true);
                    out.push(Event::Start(Tag::Link { link_type, dest_url, title, id }));
                } else {
                    link_stack.push(false);
                }
            }
            Event::End(TagEnd::Link) => {
                if link_stack.pop().unwrap_or(true) {
                    out.push(Event::End(TagEnd::Link));
                }
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                if is_safe_image_url(&dest_url) {
                    image_stack.push(true);
                    out.push(Event::Start(Tag::Image { link_type, dest_url, title, id }));
                } else {
                    image_stack.push(false);
                }
            }
            Event::End(TagEnd::Image) => {
                if image_stack.pop().unwrap_or(true) {
                    out.push(Event::End(TagEnd::Image));
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_br_tag(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.eq_ignore_ascii_case("<br>")
        || trimmed.eq_ignore_ascii_case("<br/>")
        || trimmed.eq_ignore_ascii_case("<br />")
}

/// Extract the scheme before `:` if a colon appears before any `/`, `?`, or `#`.
fn url_scheme(url: &str) -> Option<&str> {
    let before_delim = url.split(['/', '?', '#']).next().unwrap_or_default();
    let (scheme, _) = before_delim.split_once(':')?;
    Some(scheme)
}

fn has_ascii_control(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_safe_link_url(url: &str) -> bool {
    if has_ascii_control(url) {
        return false;
    }
    let u = url.trim();
    if u.starts_with("//") || u.starts_with("\\\\") || is_windows_drive_path(u) {
        return false;
    }
    match url_scheme(u) {
        Some(scheme) => {
            scheme.eq_ignore_ascii_case("http")
                || scheme.eq_ignore_ascii_case("https")
                || scheme.eq_ignore_ascii_case("mailto")
        }
        None => true,
    }
}

fn is_safe_image_url(url: &str) -> bool {
    if has_ascii_control(url) {
        return false;
    }
    let u = url.trim();
    if u.is_empty() || u.starts_with(['/', '\\']) || is_windows_drive_path(u) {
        return false;
    }
    if let Some(scheme) = url_scheme(u) {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            return u.get(scheme.len()..).is_some_and(|rest| rest.starts_with("://"));
        }
        if scheme.eq_ignore_ascii_case("data") {
            let lower = u.to_ascii_lowercase();
            return [
                "data:image/png;",
                "data:image/jpeg;",
                "data:image/gif;",
                "data:image/webp;",
                "data:image/bmp;",
            ]
            .iter()
            .any(|p| lower.starts_with(p));
        }
        return false;
    }
    // Relative image path: block parent-directory traversal (`..`, including `%2e%2e`).
    let path_part = u.split(['#', '?']).next().unwrap_or_default();
    let decoded = crate::platform::percent_decode(path_part);
    if decoded.starts_with(['/', '\\']) || is_windows_drive_path(&decoded) {
        return false;
    }
    !decoded.split(['/', '\\']).any(|seg| seg == "..")
}

/// Font for formatted copies: Office's default fonts, so a paste into Outlook or Word looks
/// like the text around it (without one, Word falls back to Times New Roman).
// "Copy Formatted" is desktop only, hence the `allow(dead_code)` for the web.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const COPY_FONT: &str = "font-family:Aptos,Calibri,'Segoe UI',Arial,sans-serif;font-size:11pt";
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const COPY_MONO: &str = "font-family:Consolas,'Cascadia Mono','Courier New',monospace;font-size:10pt";
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const COPY_CELL: &str = "border:1px solid #d0d7de;padding:4px 10px;vertical-align:top";

/// Render Markdown as HTML for the clipboard ("Copy Formatted"), for pasting into e-mails,
/// chats and Word documents.
///
/// Pasted HTML keeps inline styles but not style sheets, so every element gets its look
/// inline. Checkboxes become ☐/☑ characters (mail programs drop form fields), and images next
/// to the document (`base_url`, a `file:///…/` folder URL) get absolute addresses.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn clipboard_html(markdown: &str, base_url: Option<&str>) -> String {
    let events = sanitize_events(Parser::new_ext(markdown, markdown_options())).into_iter().map(|event| match event {
        Event::TaskListMarker(done) => Event::Text(CowStr::Borrowed(if done { "☑ " } else { "☐ " })),
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let dest_url = match base_url {
                Some(base) if is_relative_url(&dest_url) => CowStr::from(format!("{base}{dest_url}")),
                _ => dest_url,
            };
            Event::Start(Tag::Image { link_type, dest_url, title, id })
        }
        other => other,
    });
    let mut body = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut body, events);
    format!("<div style=\"{COPY_FONT}\">\n{}</div>\n", inline_styles(&body))
}

/// A link target relative to the document (not `https:`, `file:`, `/…`, `#…` or `data:`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn is_relative_url(url: &str) -> bool {
    let scheme = url.split_once(':').is_some_and(|(s, _)| {
        s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    !url.is_empty() && !scheme && !url.starts_with(['/', '\\', '#'])
}

/// Give the HTML that pulldown-cmark writes inline styles. Text is escaped by then, so a `<`
/// always starts a tag.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn inline_styles(html: &str) -> String {
    let th = format!("{COPY_CELL};background:#f6f8fa;font-weight:bold;text-align:left");
    let margin = "margin:0 0 8pt";
    let replacements: [(&str, String); 16] = [
        ("<p>", format!("<p style=\"{margin}\">")),
        ("<table>", format!("<table style=\"border-collapse:collapse;{margin}\">")),
        ("<th style=\"", format!("<th style=\"{th};")),
        ("<th>", format!("<th style=\"{th}\">")),
        ("<td style=\"", format!("<td style=\"{COPY_CELL};")),
        ("<td>", format!("<td style=\"{COPY_CELL}\">")),
        (
            "<pre>",
            format!(
                "<pre style=\"{COPY_MONO};background:#f6f8fa;border:1px solid #e3e6ea;padding:8px 10px;{margin};white-space:pre-wrap\">"
            ),
        ),
        ("<code>", format!("<code style=\"{COPY_MONO};background:#eff1f3\">")),
        ("<code class=", format!("<code style=\"{COPY_MONO}\" class=")),
        (
            "<blockquote>",
            format!("<blockquote style=\"{margin};padding:0 0 0 10pt;border-left:3px solid #d0d7de;color:#59636e\">"),
        ),
        ("<hr />", "<hr style=\"border:0;border-top:1px solid #d0d7de\" />".to_owned()),
        ("<ul>", format!("<ul style=\"{margin}\">")),
        ("<ol>", format!("<ol style=\"{margin}\">")),
        ("<ol start=", format!("<ol style=\"{margin}\" start=")),
        ("<img ", "<img style=\"max-width:100%\" ".to_owned()),
        ("<a href=", "<a style=\"color:#0969da\" href=".to_owned()),
    ];
    let headings = [(1, "18pt"), (2, "15pt"), (3, "13pt"), (4, "11pt"), (5, "11pt"), (6, "10pt")];
    let mut out = String::with_capacity(html.len() * 2);
    let mut rest = html;
    'tags: while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        for (from, to) in &replacements {
            if let Some(after) = rest.strip_prefix(from) {
                out.push_str(to);
                rest = after;
                continue 'tags;
            }
        }
        for (level, size) in headings {
            let tag = format!("<h{level}");
            if let Some(after) = rest.strip_prefix(tag.as_str())
                && after.starts_with(['>', ' '])
            {
                out.push_str(&format!("{tag} style=\"font-size:{size};font-weight:bold;margin:12pt 0 6pt\""));
                rest = after;
                continue 'tags;
            }
        }
        out.push('<');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// Escape text for use inside HTML text or attribute values.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Options for producing a complete, standalone HTML page.
pub struct PageOptions<'a> {
    pub title: &'a str,
    /// URL used to resolve relative links and images (e.g. the document's folder).
    pub base_url: Option<&'a str>,
    /// If set, the page opens the print dialog when loaded. The value is a CSP nonce, so
    /// only our own script may run (scripts embedded in the document are blocked).
    pub auto_print_nonce: Option<&'a str>,
    /// Force a paper size (CSS `@page size`, e.g. `"A4"`), used for PDF export.
    pub page_size: Option<&'a str>,
}

/// Render Markdown to a complete HTML document with a clean, print-friendly stylesheet.
pub fn standalone_html(markdown: &str, opts: &PageOptions<'_>) -> String {
    let body = markdown_to_html(markdown);
    let title = escape_html(opts.title);
    let base = opts
        .base_url
        .map(|b| format!("<base href=\"{}\">\n", escape_html(b)))
        .unwrap_or_default();
    let valid_nonce = opts
        .auto_print_nonce
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-')));
    let base_uri = if opts.base_url.is_some() { "'self' file:" } else { "'none'" };
    let (script_src, script) = match valid_nonce {
        Some(nonce) => (
            format!("'nonce-{nonce}'"),
            format!(
                "<script nonce=\"{nonce}\">window.addEventListener('load',function(){{setTimeout(function(){{window.print();}},250);}});</script>\n"
            ),
        ),
        None => ("'none'".to_owned(), String::new()),
    };
    let csp = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src 'self' file: data: https: http:; font-src 'self' data:; script-src {script_src}; object-src 'none'; frame-src 'none'; connect-src 'none'; base-uri {base_uri}\">\n"
    );
    let page_size = opts
        .page_size
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-')))
        .map(|size| format!("@page {{ size: {size}; }}\n"))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"generator\" content=\"dotMDpad\">\n{csp}{base}<title>{title}</title>\n\
         <style>\n{PAGE_CSS}{page_size}</style>\n</head>\n<body>\n<main class=\"markdown-body\">\n{body}</main>\n{script}</body>\n</html>\n"
    )
}

const PAGE_CSS: &str = r#"
:root { color-scheme: light; }
html { background: #ffffff; }
body {
  margin: 0; padding: 32px 16px; color: #1f2328; background: #ffffff;
  font: 16px/1.6 -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans", Helvetica, Arial, sans-serif;
}
.markdown-body { max-width: 860px; margin: 0 auto; word-wrap: break-word; }
h1, h2, h3, h4, h5, h6 { margin: 1.5em 0 0.6em; font-weight: 600; line-height: 1.25; }
h1 { font-size: 2em; padding-bottom: .3em; border-bottom: 1px solid #d1d9e0; }
h2 { font-size: 1.5em; padding-bottom: .3em; border-bottom: 1px solid #d1d9e0; }
h3 { font-size: 1.25em; } h4 { font-size: 1em; } h5 { font-size: .875em; } h6 { font-size: .85em; color: #59636e; }
.markdown-body > :first-child { margin-top: 0; }
p, blockquote, ul, ol, dl, table, pre, details { margin: 0 0 1em; }
a { color: #0969da; text-decoration: none; } a:hover { text-decoration: underline; }
code, pre { font-family: ui-monospace, SFMono-Regular, "Cascadia Code", Consolas, "Liberation Mono", monospace; font-size: .875em; }
code { padding: .15em .35em; background: #eff1f3; border-radius: 6px; }
pre { padding: 14px 16px; overflow: auto; line-height: 1.45; background: #f6f8fa; border: 1px solid #e3e6ea; border-radius: 8px; }
pre code { padding: 0; background: transparent; border-radius: 0; font-size: 1em; }
blockquote { padding: 0 1em; color: #59636e; border-left: .25em solid #d1d9e0; }
ul, ol { padding-left: 2em; } li + li { margin-top: .25em; }
li > input[type=checkbox] { margin: 0 .4em .2em -1.4em; vertical-align: middle; }
ul:has(> li > input[type=checkbox]) { list-style: none; }
hr { height: 2px; margin: 1.5em 0; background: #d1d9e0; border: 0; }
table { border-collapse: collapse; display: block; width: max-content; max-width: 100%; overflow: auto; }
th, td { padding: 6px 13px; border: 1px solid #d1d9e0; }
th { font-weight: 600; background: #f6f8fa; }
tr:nth-child(2n) td { background: #fafbfc; }
img { max-width: 100%; box-sizing: content-box; }
.footnote-definition { display: flex; gap: .4em; font-size: .875em; color: #59636e; }
.footnote-definition p { margin: 0; }
.markdown-alert { padding: .5em 1em; margin-bottom: 1em; border-left: .25em solid #0969da; }
@page { margin: 18mm 16mm; }
@media print {
  body { padding: 0; font-size: 11pt; }
  .markdown-body { max-width: none; }
  a { color: inherit; text-decoration: underline; }
  pre, blockquote, table, img, tr { break-inside: avoid; }
  h1, h2, h3, h4, h5, h6 { break-after: avoid; }
  pre { white-space: pre-wrap; }
  table { display: table; width: auto; }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gfm_features() {
        let html = markdown_to_html("# Hi\n\n- [x] done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~old~~");
        assert!(html.contains("<h1>Hi</h1>"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("<table>"));
        assert!(html.contains("<del>old</del>"));
    }

    #[test]
    fn standalone_page_escapes_title_and_adds_print_script() {
        let page = standalone_html(
            "text",
            &PageOptions { title: "a<b>&\"c\"", base_url: Some("file:///C:/docs/"), auto_print_nonce: Some("abc123"), page_size: Some("A4") },
        );
        assert!(page.contains("<title>a&lt;b&gt;&amp;&quot;c&quot;</title>"));
        assert!(page.contains("<base href=\"file:///C:/docs/\">"));
        assert!(page.contains("script-src 'nonce-abc123'"));
        assert!(page.contains("<script nonce=\"abc123\">"));
        assert!(page.contains("window.print()"));
        assert!(page.contains("@page { size: A4; }"));
    }

    #[test]
    fn clipboard_html_has_inline_styles() {
        let md = "# Title\n\nSome **bold** and `code`.\n\n| a | b |\n|:-:|---|\n| 1 | 2 |\n\n- [x] done\n- [ ] todo\n\n\
                  ```rust\nfn main() {}\n```\n\n> quote\n\n![pic](images/a%20b.png) ![web](https://x.org/y.png) [link](https://x.org)\n";
        let html = clipboard_html(md, Some("file:///C:/docs/"));
        assert!(html.starts_with("<div style=\"font-family:Aptos"), "{html}");
        assert!(html.contains("<h1 style=\"font-size:18pt"), "{html}");
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<code style=\"font-family:Consolas"));
        assert!(html.contains("<table style=\"border-collapse:collapse"));
        // The column alignment from the Markdown comes last, so it wins.
        assert!(html.contains(&format!("<th style=\"{COPY_CELL};background:#f6f8fa;font-weight:bold;text-align:left;text-align: center\">a</th>")), "{html}");
        assert!(html.contains(&format!("<td style=\"{COPY_CELL}\">2</td>")), "{html}");
        assert!(html.contains("☑ done") && html.contains("☐ todo"));
        assert!(!html.contains("<input"));
        assert!(html.contains("<pre style=\""));
        assert!(html.contains(&format!("<code style=\"{COPY_MONO}\" class=\"language-rust\">")), "{html}");
        assert!(html.contains("<blockquote style="));
        assert!(html.contains("src=\"file:///C:/docs/images/a%20b.png\""), "{html}");
        assert!(html.contains("src=\"https://x.org/y.png\""));
        assert!(html.contains("<a style=\"color:#0969da\" href=\"https://x.org\">"));
        // Text that looks like a tag stays text.
        let html = clipboard_html("a &lt;p&gt; b and `<td>`", None);
        assert!(html.contains("a &lt;p&gt; b"), "{html}");
        assert!(html.contains("&lt;td&gt;</code>"), "{html}");
    }

    #[test]
    fn relative_urls() {
        assert!(is_relative_url("images/a.png"));
        assert!(is_relative_url("a.png"));
        assert!(!is_relative_url("https://x.org/a.png"));
        assert!(!is_relative_url("file:///C:/a.png"));
        assert!(!is_relative_url("data:image/png;base64,xx"));
        assert!(!is_relative_url("/abs.png"));
        assert!(!is_relative_url("#frag"));
        assert!(!is_relative_url(""));
    }

    #[test]
    fn plain_export_has_no_script() {
        let page = standalone_html("x", &PageOptions { title: "t", base_url: None, auto_print_nonce: None, page_size: None });
        assert!(!page.contains("<script"));
        assert!(!page.contains("<base"));
        assert!(page.contains("Content-Security-Policy"));
        assert!(page.contains("script-src 'none'"));
        assert!(page.contains("object-src 'none'"));
        assert!(page.contains("frame-src 'none'"));
        assert!(page.contains("connect-src 'none'"));
    }

    #[test]
    fn sanitizes_raw_html_heading_attrs_and_unsafe_urls() {
        let md = "# Title {#safe onclick=\"alert(1)\" style=\"color:red\"}\n\n\
                  <script>alert(1)</script>\n\n\
                  <iframe src=\"file:///etc/passwd\"></iframe>\n\n\
                  line1<br>line2 and <img src=x onerror=alert(1)>\n\n\
                  [bad](javascript:alert(1)) [ctrl](<java&#9;script:alert(1)>) [local](file:///etc/passwd) [ok](https://example.com) [rel](plan.md)\n\n\
                  ![lfi](file:///etc/passwd) ![trav](../../secret.png) ![enc](%2e%2e/secret.png) ![unc](//evil.test/a.png) ![svg](data:image/svg+xml,<svg/>) ![ok](images/a.png) ![png](data:image/png;base64,AA==)\n";
        let html = markdown_to_html(md);
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<iframe"), "{html}");
        assert!(!html.contains("onerror"), "{html}");
        assert!(!html.contains("onclick"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(!html.contains("java\tscript:"), "{html}");
        assert!(!html.contains("file:///etc/passwd"), "{html}");
        assert!(!html.contains("../../secret.png"), "{html}");
        assert!(!html.contains("%2e%2e/secret.png"), "{html}");
        assert!(!html.contains("//evil.test"), "{html}");
        assert!(!html.contains("image/svg+xml"), "{html}");
        assert!(html.contains("<h1 id=\"safe\">Title</h1>"), "{html}");
        assert!(html.contains("line1<br />\nline2"), "{html}");
        assert!(html.contains("href=\"https://example.com\""), "{html}");
        assert!(html.contains("href=\"plan.md\""), "{html}");
        assert!(html.contains("src=\"images/a.png\""), "{html}");
        assert!(html.contains("src=\"data:image/png;base64,AA==\""), "{html}");

        // Clipboard HTML also strips raw scripts and unsafe links/images.
        let clip = clipboard_html(md, Some("file:///C:/docs/"));
        assert!(!clip.contains("<script"), "{clip}");
        assert!(!clip.contains("onerror"), "{clip}");
        assert!(!clip.contains("javascript:"), "{clip}");
        assert!(!clip.contains("secret.png"), "{clip}");
        assert!(clip.contains("src=\"file:///C:/docs/images/a.png\""), "{clip}");

        // Invalid nonce / page_size cannot break out of attributes or <style>.
        let page = standalone_html(
            "hi",
            &PageOptions {
                title: "t",
                base_url: None,
                auto_print_nonce: Some("x\"'><script>alert(1)</script>"),
                page_size: Some("A4; } </style><script>alert(1)</script>"),
            },
        );
        assert!(!page.contains("<script"), "{page}");
        assert!(page.contains("script-src 'none'"), "{page}");
        assert!(!page.contains("@page { size:"), "{page}");
    }
}
