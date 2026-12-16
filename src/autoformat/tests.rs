use super::*;

fn fmt(s: &str) -> String {
    autoformat(s).0
}

#[test]
fn headings_from_titles_caps_numbers_and_underlines() {
    let raw = "Project Plan\n\nThis document describes the plan for the next quarter.\n\n\
               BACKGROUND\n\nWe started last year with a small team.\n\n\
               2.1 Scope and Goals\n\nThe scope is limited.\n\nResults\n=======\n\nAll good.";
    let out = fmt(raw);
    assert!(out.starts_with("# Project Plan\n\n"), "{out}");
    assert!(out.contains("\n## BACKGROUND\n"), "{out}");
    assert!(out.contains("\n### 2.1 Scope and Goals\n"), "{out}");
    assert!(out.contains("\n## Results\n") || out.contains("\n# Results\n"), "{out}");
}

#[test]
fn sentences_and_greetings_are_not_headings() {
    let out = fmt("Hi Anna\n\nSee you tomorrow\n\nThanks for the help\n\nBest regards\n\nJohn");
    assert!(!out.contains('#'), "{out}");
}

#[test]
fn title_followed_directly_by_paragraph() {
    let out = fmt("Introduction\nThis paragraph explains what the project is about and why it matters.");
    assert_eq!(out, "# Introduction\n\nThis paragraph explains what the project is about and why it matters.");
}

#[test]
fn bullets_numbers_nesting_and_tasks() {
    let raw = "Shopping:\n• Milk\n• Bread\n   ◦ Rye\n   ◦ White\n1) First\n2) Second\n[ ] call Bob\n☑ pay rent";
    let out = fmt(raw);
    assert_eq!(
        out,
        "**Shopping:**\n\n- Milk\n- Bread\n  - Rye\n  - White\n1. First\n2. Second\n- [ ] call Bob\n- [x] pay rent"
    );
}

#[test]
fn lettered_items_need_a_sequence() {
    assert_eq!(fmt("a) one\nb) two"), "1. one\n2. two");
    assert_eq!(fmt("A. Smith wrote this book in 1999 and it sold well."), "A. Smith wrote this book in 1999 and it sold well.");
}

#[test]
fn list_followed_by_paragraph_and_wrapped_items() {
    let out = fmt("- first item that is\nwrapped onto two lines\n- second\nThis is a new paragraph.");
    assert_eq!(out, "- first item that is\n  wrapped onto two lines\n- second\n\nThis is a new paragraph.");
}

#[test]
fn loose_numbered_list_is_not_headings() {
    let out = fmt("1. Apples\n\n2. Pears\n\n3. Plums");
    assert!(!out.contains('#'), "{out}");
}

#[test]
fn tables_from_tabs_pipes_and_spaces() {
    let tsv = fmt("Name\tAge\tCity\nAnn\t31\tOslo\nBo\t27\tRome");
    assert_eq!(tsv, "| Name | Age | City |\n| --- | ---: | --- |\n| Ann | 31 | Oslo |\n| Bo | 27 | Rome |");
    let pipes = fmt("Name | Score\nAnn | 2");
    assert_eq!(pipes, "| Name | Score |\n| --- | ---: |\n| Ann | 2 |");
    let titled = fmt("Intro text.\n\nNumbers\nRegion\tRevenue\nNordics\t1,200\n\nEnd.");
    assert!(titled.contains("## Numbers\n\n| Region | Revenue |\n| --- | ---: |\n| Nordics | 1,200 |"), "{titled}");
    let spaces = fmt("Item      Qty   Price\nApple     3     1.20\nPear      10    0.80");
    assert!(spaces.starts_with("| Item | Qty | Price |\n| --- | ---: | ---: |"), "{spaces}");
}

#[test]
fn indented_code_becomes_fenced() {
    let out = fmt("Run this:\n\n    cargo build\n    cargo run");
    assert_eq!(out, "Run this:\n\n```\ncargo build\ncargo run\n```");
}

#[test]
fn links_and_emails() {
    let out = fmt("See https://example.com/docs. Mail ann@example.org or visit www.rust-lang.org!");
    assert_eq!(
        out,
        "See <https://example.com/docs>. Mail <ann@example.org> or visit [www.rust-lang.org](https://www.rust-lang.org)!"
    );
    // Existing links, autolinks and code are left alone.
    let md = "[x](https://a.b) <https://c.d> `https://e.f`";
    assert_eq!(fmt(md), md);
    // Parentheses: keep balanced ones, drop a closing one that ends the sentence.
    assert_eq!(fmt("(see https://en.wikipedia.org/wiki/Rust_(language))"), "(see <https://en.wikipedia.org/wiki/Rust_(language)>)");
}

#[test]
fn labels_rules_and_line_breaks() {
    assert_eq!(fmt("Note: back up first."), "**Note:** back up first.");
    assert_eq!(fmt("Some text here.\n\n=====\n\nMore text."), "Some text here.\n\n---\n\nMore text.");
    assert_eq!(fmt("Links: https://example.com"), "Links: <https://example.com>", "label lines aren't headings");
    assert_eq!(fmt("Jane Doe\n12 Main Street\nSpringfield"), "Jane Doe  \n12 Main Street  \nSpringfield");
}

#[test]
fn markdown_is_left_unchanged() {
    for doc in [crate::samples::WELCOME, crate::samples::CHEATSHEET] {
        let (out, report) = autoformat(doc);
        assert_eq!(out, doc, "report: {report:?}");
        assert_eq!(report.total(), 0);
    }
}

#[test]
fn formatting_is_idempotent() {
    let raw = "Meeting Notes\n\nATTENDEES\n• Ann\n• Bo\n\nAction items:\n1) Send report to ann@example.org\n2) Book room\n   - big one\n\nLinks: https://example.com\n\nName\tRole\nAnn\tLead\n\n    let x = 1;\n\nNote: done";
    let once = fmt(raw);
    let twice = fmt(&once);
    assert_eq!(once, twice);
}

#[test]
fn report_summary() {
    let (_, report) = autoformat("Title Here\n\nText with https://x.example.\n\n- a\n• b");
    assert_eq!(report.summary(), "1 heading, 1 list, 1 link");
    assert_eq!(Report::default().summary(), "nothing to change");
}

#[test]
fn detects_existing_markdown() {
    assert!(looks_like_markdown("# Title\n\nSome **bold** text"));
    assert!(!looks_like_markdown("Just some\nplain text\n- with a dash"));
}

#[test]
fn paste_rules() {
    let raw = "Agenda\n• Budget\n• Hiring";
    let (out, _) = format_paste("Some text\n\n", raw).expect("plain multi-line text is formatted");
    assert_eq!(out, "## Agenda\n\n- Budget\n- Hiring", "a section, not the document title");
    let (top, _) = format_paste("", raw).unwrap();
    assert!(top.starts_with("# Agenda"), "pasted at the top of an empty document: {top}");
    assert!(format_paste("", "just one line with https://x.example").is_none(), "single lines are left alone");
    assert!(format_paste("```\nlet a = 1;\n", raw).is_none(), "nothing inside code blocks");
    assert!(format_paste("```\ncode\n```\n\n", raw).is_some(), "closed code blocks don't count");
    assert!(format_paste("", "# Title\n\nSome **bold** text").is_none(), "Markdown is pasted as-is");
    assert!(format_paste("", "plain line one.\nplain line two that is a bit longer than the first.").is_none());
}

#[test]
fn keeps_trailing_newline_and_crlf_input() {
    assert_eq!(fmt("• a\r\n• b\r\n"), "- a\n- b\n");
}

// -----------------------------------------------------------------------
// Line helpers
// -----------------------------------------------------------------------

#[test]
fn clean_line_normalizes_spaces_and_keeps_hard_breaks() {
    assert_eq!(clean_line("a\u{00A0}b\u{202F}c"), "a b c", "odd spaces become plain spaces");
    assert_eq!(clean_line("\u{FEFF}Ti\u{200B}tle"), "Title", "zero-width characters are dropped");
    assert_eq!(clean_line("text "), "text", "a single trailing space is noise");
    assert_eq!(clean_line("text   "), "text  ", "two or more trailing spaces are a hard break");
    assert_eq!(clean_line("text \t"), "text\t", "trailing tabs may be empty table cells");
    assert_eq!(clean_line("a\tb\t\t"), "a\tb\t\t");
    assert_eq!(clean_line("\t"), "");
    assert_eq!(clean_line("    "), "", "blank lines stay blank");
    assert_eq!(clean_line("  indented"), "  indented", "leading indentation is kept");
}

#[test]
fn indent_width_counts_tabs_as_four() {
    assert_eq!(indent_width("x"), 0);
    assert_eq!(indent_width("   x"), 3);
    assert_eq!(indent_width("\t  x"), 6);
    assert_eq!(indent_width("\t\tx"), 8);
}

fn item(line: &str, letters: bool) -> Option<(usize, Marker, String)> {
    parse_item(line, letters).map(|i| (i.indent, i.marker, i.text))
}

#[test]
fn parse_item_bullets() {
    for line in ["- a", "* a", "+ a", "-\ta", "• a", "•a", "● a", "▪ a", "– a", "— a", "► a", "→ a"] {
        assert_eq!(item(line, false), Some((0, Marker::Bullet, "a".into())), "{line:?}");
    }
    assert_eq!(item("   ◦ nested", false), Some((3, Marker::Bullet, "nested".into())));
    // ASCII bullets need a space; a bare marker is not an item.
    for line in ["-a", "*emphasis*", "+1", "-", "• ", "--- ", "**bold** text"] {
        assert_eq!(item(line, false), None, "{line:?}");
    }
}

#[test]
fn parse_item_tasks() {
    let task = |done: bool, text: &str| Some((0, Marker::Task(done), text.to_owned()));
    assert_eq!(item("- [ ] open", false), task(false, "open"));
    assert_eq!(item("- [x] done", false), task(true, "done"));
    assert_eq!(item("* [X] done", false), task(true, "done"));
    assert_eq!(item("[ ] open", false), task(false, "open"));
    assert_eq!(item("[] open", false), task(false, "open"));
    assert_eq!(item("☐ open", false), task(false, "open"));
    assert_eq!(item("☑ done", false), task(true, "done"));
    assert_eq!(item("☒ done", false), task(true, "done"));
    assert_eq!(item("✓done", false), task(true, "done"));
    assert_eq!(item("✅ shipped", false), task(true, "shipped"));
    assert_eq!(item("• ☐ open", false), task(false, "open"));
    // Brackets need a following space, and a checkbox needs text.
    assert_eq!(item("[ ]x", false), None);
    assert_eq!(item("[x]", false), None);
    assert_eq!(item("[link](https://x.example) text", false), None);
}

#[test]
fn parse_item_numbers_and_letters() {
    assert_eq!(item("1. one", false), Some((0, Marker::Number(1), "one".into())));
    assert_eq!(item("12) twelve", false), Some((0, Marker::Number(12), "twelve".into())));
    assert_eq!(item("(3) three", false), Some((0, Marker::Number(3), "three".into())));
    assert_eq!(item("  7.  seven", false), Some((2, Marker::Number(7), "seven".into())));
    assert_eq!(item("1234. too many digits", false), None);
    assert_eq!(item("1.5 million people", false), None, "decimals are not items");
    assert_eq!(item("2024 was a good year", false), None);
    // Letters only count when asked for.
    assert_eq!(item("b) two", false), None);
    assert_eq!(item("b) two", true), Some((0, Marker::Letter(2), "two".into())));
    assert_eq!(item("(C) three", true), Some((0, Marker::Letter(3), "three".into())));
    assert_eq!(item("ab) not a letter item", true), None);
}

#[test]
fn rules_and_fences() {
    for rule in ["---", "***", "___", "===", "~~~", "* * *", "- - -", "==========", " ---- "] {
        assert!(is_rule_line(rule), "{rule:?}");
    }
    for not_rule in ["--", "-=-", "", "   ", "--- a", "-*-"] {
        assert!(!is_rule_line(not_rule), "{not_rule:?}");
    }
    assert_eq!(fence_of("```"), Some(('`', 3)));
    assert_eq!(fence_of("```rust"), Some(('`', 3)));
    assert_eq!(fence_of("  ~~~~"), Some(('~', 4)));
    assert_eq!(fence_of("``"), None);
    assert_eq!(fence_of("code"), None);
    assert_eq!(fence_of(""), None);
}

#[test]
fn fence_tracking() {
    assert!(!ends_inside_fence(""));
    assert!(ends_inside_fence("```\ncode"));
    assert!(!ends_inside_fence("```\ncode\n```"));
    assert!(ends_inside_fence("~~~\n```\n"), "``` does not close ~~~");
    assert!(ends_inside_fence("````\n```\n"), "a shorter fence does not close a longer one");
    assert!(!ends_inside_fence("````\n```\n````\n"));
    assert!(ends_inside_fence("```\n```python\n"), "a fence with an info string does not close");
    assert!(ends_inside_fence("```\na\n```\n\n~~~\nb\n"));
}

#[test]
fn trim_url_drops_sentence_punctuation() {
    assert_eq!(trim_url("https://a.example/c."), "https://a.example/c");
    assert_eq!(trim_url("https://a.example/c?!"), "https://a.example/c");
    assert_eq!(trim_url("https://a.example/c\","), "https://a.example/c");
    assert_eq!(trim_url("https://a.example/x)"), "https://a.example/x");
    assert_eq!(trim_url("https://a.example/(x)"), "https://a.example/(x)");
    assert_eq!(trim_url("https://a.example/?q=1&r=2"), "https://a.example/?q=1&r=2");
    assert_eq!(trim_url("..."), "");
}

#[test]
fn numeric_cells() {
    for n in ["1", "1,200", "3.50", "$3.50", "€ 5", "£10", "-4", "+4", "12%", "1 000"] {
        assert!(is_numeric(n), "{n:?}");
    }
    for s in ["", " ", "-", "abc", "1a", "v1.2", "N/A", "12:30"] {
        assert!(!is_numeric(s), "{s:?}");
    }
}

// -----------------------------------------------------------------------
// Headings
// -----------------------------------------------------------------------

#[test]
fn heading_for_accepts_titles() {
    assert_eq!(heading_for("Quarterly Results", false), Some((2, "Quarterly Results".into())));
    assert_eq!(heading_for("Quarterly Results", true), Some((1, "Quarterly Results".into())));
    assert_eq!(heading_for("  Overview  ", false), Some((2, "Overview".into())));
    assert_eq!(heading_for("FAQ", false), Some((2, "FAQ".into())));
    assert_eq!(heading_for("NEXT STEPS", true), Some((1, "NEXT STEPS".into())));
    assert_eq!(heading_for("Økonomi og Planlægning", false), Some((2, "Økonomi og Planlægning".into())));
    assert_eq!(heading_for("Risks and Mitigations", false), Some((2, "Risks and Mitigations".into())));
}

#[test]
fn heading_for_numbered_sections_use_depth() {
    assert_eq!(heading_for("1 Introduction", false), Some((2, "1 Introduction".into())));
    assert_eq!(heading_for("1. Introduction", true), Some((2, "1. Introduction".into())));
    assert_eq!(heading_for("2.1 Scope", false), Some((3, "2.1 Scope".into())));
    assert_eq!(heading_for("1.2.3 Deep Section", false), Some((4, "1.2.3 Deep Section".into())));
    assert_eq!(heading_for("1.2.3.4.5.6 Very Deep", false), Some((6, "1.2.3.4.5.6 Very Deep".into())));
    assert_eq!(heading_for("3 apples and pears", false), None, "a count, not a section");
}

#[test]
fn heading_for_rejects_sentences_and_content() {
    for line in [
        "A",                                                       // too short
        "2024",                                                    // no letters
        "Ends with a period.",
        "Is this a question?",
        "Wow!",
        "Section (draft)",
        "Items:",
        "the lower case start",
        "The results of the survey were mixed",                   // sentence case
        "One Two Three Four Five Six Seven Eight Nine Ten Eleven", // too many words
        "Contact: Ann",
        "See https://example.com",
        "ann@example.org",
        "Visit www.example.com",
        "Dear John",
        "Thanks, Bob",
        "Best Regards",
        "Ok",
        "# Already",
        "> Quoted",
        "- Bullet",
        "**Bold Label**",
        "[Link](https://x.example)",
        "| Table | Row",
    ] {
        assert_eq!(heading_for(line, true), None, "{line:?}");
    }
}

#[test]
fn only_the_first_title_becomes_h1() {
    assert_eq!(fmt("Project Plan\n\nText.\n\nBudget\n\nMore."), "# Project Plan\n\nText.\n\n## Budget\n\nMore.");
    // When the document doesn't start with a title, later titles are sections.
    assert_eq!(fmt("some intro text here\n\nBudget\n\nMore."), "some intro text here\n\n## Budget\n\nMore.");
    // An existing "# Title" anywhere means no other line becomes the title.
    assert_eq!(fmt("Overview\n\nSome text here.\n\n# Real Title"), "## Overview\n\nSome text here.\n\n# Real Title");
    // In the middle of a document (autoformat_part with may_have_title = false).
    assert_eq!(autoformat_part("Overview\n\nSome text here.", false).0, "## Overview\n\nSome text here.");
}

#[test]
fn a_title_needs_something_after_it() {
    assert_eq!(fmt("Just A Title"), "Just A Title", "a lone line is left alone");
    assert_eq!(fmt("Text first.\n\nClosing Words"), "Text first.\n\nClosing Words");
}

#[test]
fn addresses_and_signatures_are_not_title_plus_paragraph() {
    assert_eq!(fmt("Ann\nMain St"), "Ann  \nMain St");
    assert_eq!(fmt("Ann Berg\nProduct Lead\nAcme Corp"), "Ann Berg  \nProduct Lead  \nAcme Corp");
    // A short sentence still counts as the paragraph under a title.
    assert_eq!(fmt("Summary\nAll tests pass now."), "# Summary\n\nAll tests pass now.");
}

#[test]
fn numbered_sections_become_headings() {
    assert_eq!(
        fmt("1. Introduction\n\nThis is the start.\n\n2. Method\n\nWe measured things."),
        "## 1. Introduction\n\nThis is the start.\n\n## 2. Method\n\nWe measured things."
    );
}

#[test]
fn setext_underlines() {
    assert_eq!(fmt("Title\n=====\n\nText."), "# Title\n\nText.");
    assert_eq!(fmt("Intro.\n\nSub Part\n--------\n\nText."), "Intro.\n\n## Sub Part\n\nText.");
}

#[test]
fn hashtags_are_not_headings() {
    assert_eq!(fmt("#rustlang is trending\n\nToday."), "#rustlang is trending\n\nToday.");
}

#[test]
fn existing_heading_with_raw_body() {
    assert_eq!(fmt("# Notes\n• a\n• b"), "# Notes\n\n- a\n- b");
}

// -----------------------------------------------------------------------
// Lists
// -----------------------------------------------------------------------

#[test]
fn nested_bullets_with_tabs() {
    assert_eq!(fmt("• Fruit\n\t• Apple\n\t\t• Green\n• Veg"), "- Fruit\n  - Apple\n    - Green\n- Veg");
}

#[test]
fn letters_nested_under_numbers() {
    assert_eq!(fmt("1) Prepare\n   a) wash\n   b) cut\n2) Cook"), "1. Prepare\n   1. wash\n   2. cut\n2. Cook");
}

#[test]
fn nested_lettered_lists_restart_per_parent() {
    assert_eq!(
        fmt("1) One\n   a) x\n   b) y\n2) Two\n   a) z\n   b) w"),
        "1. One\n   1. x\n   2. y\n2. Two\n   1. z\n   2. w"
    );
}

#[test]
fn numbers_are_kept_as_written() {
    assert_eq!(fmt("3) c\n4) d"), "3. c\n4. d");
    assert_eq!(fmt("(1) a\n(2) b"), "1. a\n2. b");
}

#[test]
fn task_list_content_nests_after_the_dash() {
    assert_eq!(fmt("☐ pack\n    • tent\n☑ book"), "- [ ] pack\n  - tent\n- [x] book");
}

#[test]
fn list_intro_lines() {
    // A long intro sentence ending in ':' stays a paragraph.
    let long = "These are all the things we need to buy before the trip starts:";
    assert_eq!(fmt(&format!("{long}\n- tent\n- stove")), format!("{long}\n\n- tent\n- stove"));
    // An already bold label is kept as it is.
    assert_eq!(fmt("**Shopping:**\n- milk"), "**Shopping:**\n\n- milk");
    // Several intro lines become a paragraph.
    assert_eq!(
        fmt("We met on Monday and talked about the plan for next year.\nThese came up:\n- a\n- b"),
        "We met on Monday and talked about the plan for next year.\nThese came up:\n\n- a\n- b"
    );
}

#[test]
fn large_paste_with_alternating_lists_and_prose() {
    let pairs = 20_000;
    let pasted = "• item\nThis is prose.\n".repeat(pairs);
    let (formatted, report) = format_paste("", &pasted).unwrap();
    let mut expected = "- item\n\nThis is prose.\n\n".repeat(pairs);
    expected.pop();
    assert_eq!(formatted, expected);
    assert_eq!(report.lists, pairs);
}

#[test]
fn links_inside_list_items() {
    assert_eq!(fmt("• docs: https://docs.example\n• mail ann@example.org"), "- docs: <https://docs.example>\n- mail <ann@example.org>");
}

#[test]
fn indented_block_after_list_stays_in_the_item() {
    // A continuation paragraph keeps its indentation instead of becoming code or
    // a paragraph outside the list.
    assert_eq!(fmt("- step one\n\n    more detail for step one"), "- step one\n\n    more detail for step one");
    assert_eq!(fmt("• a\n\n  ◦ b\n  ◦ c"), "- a\n\n  - b\n  - c");
    // Already Markdown: unchanged.
    let md = "- a\n\n  - b\n\n  continued";
    assert_eq!(fmt(md), md);
}

// -----------------------------------------------------------------------
// Tables
// -----------------------------------------------------------------------

#[test]
fn table_cells_escape_pipes_and_link_urls() {
    assert_eq!(
        fmt("Name\tSite\nAnn\thttps://ann.example\nBo\tx|y"),
        "| Name | Site |\n| --- | --- |\n| Ann | <https://ann.example> |\n| Bo | x\\|y |"
    );
}

#[test]
fn spreadsheet_quirks() {
    // Empty last cells are data, not a ragged table.
    assert_eq!(
        fmt("Name\tNote\nAnn\t\nBo\tok"),
        "| Name | Note |\n| --- | --- |\n| Ann |  |\n| Bo | ok |"
    );
    // A trailing tab on every row is dropped.
    assert_eq!(fmt("A\tB\t\nx\t2\t"), "| A | B |\n| --- | ---: |\n| x | 2 |");
    // An empty top-left header cell.
    assert_eq!(fmt("\tQ1\tQ2\nSales\t10\t12"), "|  | Q1 | Q2 |\n| --- | ---: | ---: |\n| Sales | 10 | 12 |");
    // An all-empty column is not "numeric".
    assert_eq!(fmt("A\tB\tC\nx\t\t1\ny\t\t2"), "| A | B | C |\n| --- | --- | ---: |\n| x |  | 1 |\n| y |  | 2 |");
}

#[test]
fn numeric_alignment_ignores_the_header_and_blank_cells() {
    assert_eq!(
        fmt("Item\tPrice\nApple\t$1.20\nPear\t\nPlum\t0.80"),
        "| Item | Price |\n| --- | ---: |\n| Apple | $1.20 |\n| Pear |  |\n| Plum | 0.80 |"
    );
}

#[test]
fn non_tables_stay_text() {
    // Ragged rows.
    assert!(!fmt("Name\tAge\nAnn").contains("| ---"));
    assert!(!fmt("a | b\nc").contains("| ---"));
    // Space-aligned columns need three rows.
    assert!(!fmt("Item    Qty\nApple   3").contains('|'));
    // Prose with double spaces after sentences.
    let prose = "This is  a sentence.\nAnother  one here.\nAnd  a third.";
    assert!(!fmt(prose).contains('|'), "{}", fmt(prose));
    // Tab-indented lines are code, not a table with an empty first column.
    assert_eq!(fmt("Code:\n\n\tlet x = 1;\n\tlet y = 2;"), "Code:\n\n```\nlet x = 1;\nlet y = 2;\n```");
}

#[test]
fn unicode_tables() {
    assert_eq!(
        fmt("Navn\tBy\nÆble\tÅrhus\nØl\tKøbenhavn"),
        "| Navn | By |\n| --- | --- |\n| Æble | Århus |\n| Øl | København |"
    );
}

#[test]
fn intro_sentence_above_a_table_is_a_paragraph() {
    assert_eq!(
        fmt("Here are the numbers.\nRegion\tRevenue\nNordics\t1,200"),
        "Here are the numbers.\n\n| Region | Revenue |\n| --- | ---: |\n| Nordics | 1,200 |"
    );
}

#[test]
fn table_after_a_list_and_prose() {
    assert_eq!(
        fmt("• item\nHere are the numbers.\nRegion\tRevenue\nNordics\t2"),
        "- item\n\nHere are the numbers.\n\n| Region | Revenue |\n| --- | ---: |\n| Nordics | 2 |"
    );
}

#[test]
fn markdown_tables_are_left_alone() {
    let md = "| a | b |\n|---|---|\n| 1 | 2 |";
    assert_eq!(fmt(md), md);
    let aligned = "| Name | Qty |\n| :--- | ---: |\n| Ann | 2 |";
    assert_eq!(fmt(aligned), aligned);
}

// -----------------------------------------------------------------------
// Code, quotes, HTML
// -----------------------------------------------------------------------

#[test]
fn fenced_code_is_never_touched() {
    for md in [
        "```\nTITLE\n• not a list\nhttps://x.example\nNote: x\n```",
        "~~~\nA\n\nB  \n\n\tC\tD\n~~~",
        "````\n```\nnested\n```\n````",
        "```\nunclosed\n\n• x",
        "```\ncode\n```python\nstill code\n```",
    ] {
        assert_eq!(fmt(md), md);
    }
    // Raw text around a fence is still formatted.
    assert_eq!(fmt("• a\n\n```\n• b\n```\n\n• c"), "- a\n\n```\n• b\n```\n\n- c");
}

#[test]
fn indented_code_keeps_relative_indentation() {
    assert_eq!(
        fmt("Example:\n\n    fn main() {\n        println!(\"hi\");\n    }"),
        "Example:\n\n```\nfn main() {\n    println!(\"hi\");\n}\n```"
    );
}

#[test]
fn quotes_and_html_are_kept() {
    assert_eq!(fmt("> Quoted line\n> another"), "> Quoted line\n> another");
    assert_eq!(fmt("> see https://x.example"), "> see <https://x.example>", "links in quotes still work");
    assert_eq!(fmt("<div>\nTITLE\n• x\n</div>"), "<div>\nTITLE\n• x\n</div>");
}

// -----------------------------------------------------------------------
// Inline: links, labels, line breaks
// -----------------------------------------------------------------------

#[test]
fn link_edge_cases() {
    assert_eq!(fmt("http://a.example and https://b.example/x?y=1#z."), "<http://a.example> and <https://b.example/x?y=1#z>.");
    assert_eq!(fmt("Mail: first.last+tag@sub.example.co.uk."), "Mail: <first.last+tag@sub.example.co.uk>.");
    assert_eq!(fmt("Too short: http://"), "Too short: http://");
    assert_eq!(fmt("Not an address: user@localhost"), "Not an address: user@localhost");
    assert_eq!(fmt("ftp://files.example/x is not linked"), "ftp://files.example/x is not linked");
    // Inside inline code, existing links, images and autolinks: untouched.
    for md in [
        "`curl https://x.example`",
        "``a `https://x.example` b``",
        "![logo](https://x.example/logo.png)",
        "<ann@example.org>",
        "[www.example.com](https://www.example.com)",
    ] {
        assert_eq!(fmt(md), md);
    }
}

#[test]
fn several_links_in_one_line() {
    let (out, report) = autoformat("a https://x.example b https://y.example c z@x.example");
    assert_eq!(out, "a <https://x.example> b <https://y.example> c <z@x.example>");
    assert_eq!(report.links, 3);
}

#[test]
fn labels() {
    assert_eq!(fmt("TODO: fix this."), "**TODO:** fix this.");
    assert_eq!(fmt("fyi : it works."), "**fyi:** it works.");
    assert_eq!(fmt("P.S. : one more thing."), "**P.S.:** one more thing.");
    assert_eq!(fmt("Warning:"), "**Warning:**");
    assert_eq!(fmt("Notes: not a label word."), "Notes: not a label word.");
    assert_eq!(fmt("A sentence with Note: inside."), "A sentence with Note: inside.", "only at the start");
    assert_eq!(fmt("**Note:** already bold."), "**Note:** already bold.");
}

#[test]
fn line_breaks_only_for_short_lines() {
    let prose = "This is a long line of prose that goes on and on and on.\nAnd the next line wraps too, as text from e-mails does.";
    assert_eq!(fmt(prose), prose);
    // Existing hard breaks (spaces or backslash) are not doubled.
    assert_eq!(fmt("Jane Doe  \n12 Main Street\nSpringfield"), "Jane Doe  \n12 Main Street  \nSpringfield");
    assert_eq!(fmt("Jane Doe\\\n12 Main St\\\nTown"), "Jane Doe\\\n12 Main St\\\nTown");
}

// -----------------------------------------------------------------------
// Whole documents, reports, paste
// -----------------------------------------------------------------------

#[test]
fn empty_and_blank_input() {
    assert_eq!(autoformat(""), (String::new(), Report::default()));
    assert_eq!(autoformat("\n\n  \n").0, "");
}

#[test]
fn leading_newline_is_kept_for_pastes() {
    assert_eq!(autoformat_part("\n• a\n• b", false).0, "\n- a\n- b");
    assert_eq!(autoformat_part("\n\n• a\n• b\n", false).0, "\n- a\n- b\n");
}

#[test]
fn lone_carriage_returns_are_line_breaks() {
    assert_eq!(fmt("• a\r• b"), "- a\n- b");
}

#[test]
fn blank_lines_are_collapsed_between_blocks() {
    assert_eq!(fmt("First para.\n\n\n\nSecond para."), "First para.\n\nSecond para.");
}

#[test]
fn report_counts_each_kind() {
    let (_, report) = autoformat("Name\tAge\nAnn\t3\n\n    code\n\n*****\n\nNote: x.\n\nAnn\nMain St");
    assert_eq!(
        report,
        Report { tables: 1, code_blocks: 1, other: 2, line_breaks: 1, ..Report::default() },
        "rule + label count as 'other'"
    );
    assert_eq!(report.total(), 5);
    // A "---" rule is already Markdown.
    assert_eq!(autoformat("a.\n\n---\n\nb.").1, Report::default());
}

#[test]
fn report_summary_pluralizes() {
    let r = Report { headings: 2, lists: 1, tables: 3, code_blocks: 1, links: 0, line_breaks: 2, other: 1 };
    assert_eq!(r.summary(), "2 headings, 1 list, 3 tables, 1 code block, 2 line-break blocks, 1 other fix");
    assert_eq!(r.total(), 10);
}

#[test]
fn more_markdown_detection() {
    assert!(looks_like_markdown("[link](http://x)\nand **bold**"));
    assert!(looks_like_markdown("- [ ] task\n- [x] done"));
    assert!(looks_like_markdown("> quote\n> more"));
    assert!(looks_like_markdown("| a | b |\n|---|---|\n# Title"));
    assert!(looks_like_markdown("```\ncode\n```"));
    assert!(!looks_like_markdown("**bold** once is not enough"));
    assert!(!looks_like_markdown(""));
    assert!(!looks_like_markdown("#hashtag\n#another"));
}

#[test]
fn more_paste_rules() {
    let raw = "Agenda\n• Budget\n• Hiring";
    assert!(format_paste("~~~\n", raw).is_none(), "inside a ~~~ fence");
    assert!(format_paste("````\n```\n", raw).is_none(), "inside a longer fence");
    assert!(format_paste("````\n```\n````\n", raw).is_some(), "after a closed longer fence");
    let (out, report) = format_paste("", "• a\r\n• b").expect("CRLF lists are formatted");
    assert_eq!(out, "- a\n- b");
    assert_eq!(report.lists, 1);
    assert!(format_paste("", "  \n  ").is_none(), "whitespace only");
    assert!(format_paste("", "- a\n- b").is_none(), "already Markdown, nothing to change");
}

/// Realistic raw inputs: formatting must be stable (a second run changes nothing) and
/// must never lose a word.
#[test]
fn realistic_inputs_are_stable_and_keep_every_word() {
    let samples = [
        "QUARTERLY REVIEW\n\nHi team,\n\nHere are the notes from Tuesday.\n\nAttendees:\n• Ann (lead)\n• Bo\n• Cy\n\nDecisions\n1) Ship v2 in March\n2) Hire one more engineer\n   a) backend\n   b) frontend\n\nNumbers\nRegion\tQ1\tQ2\nNordics\t1,200\t1,350\nGermany\t900\t1,010\n\nTo reproduce run:\n\n    cargo build --release\n    ./target/release/app\n\nDocs at https://docs.example.com/v2. Questions to ann@example.org.\n\nNote: the room is booked until 5.\n\nBest regards\nAnn\nProduct Lead\n",
        "Packing list\n\n☐ passport\n☐ charger\n☑ tickets\n\nAddress\nHotel Bellevue\nMain Street 12\n8000 Aarhus\n",
        "1. Introduction\n\nThe aim is simple.\n\n2. Method\n\nWe asked people.\n\n2.1 Survey Design\n\nTen questions.\n\nItem      Qty   Price\nApple     3     1.20\nPear      10    0.80\n",
        "Install\n=======\n\nDownload from www.example.com and unpack it.\n\n- step one\n\n    more detail\n\n- step two\n\n----\n\nP.S. : thanks!",
    ];
    // Single letters are skipped: "a)" list markers legitimately become "1.".
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1).map(str::to_owned).collect()
    };
    for raw in samples {
        let once = fmt(raw);
        let twice = fmt(&once);
        assert_eq!(once, twice, "not stable:\n{once}");
        // Every word of the input is still there, in order (URLs may be repeated
        // in `[www.x](https://www.x)` links, so check as a subsequence).
        let out_words = words(&once);
        let mut it = out_words.iter();
        for w in words(raw) {
            assert!(it.any(|o| *o == w), "lost or reordered {w:?} in:\n{once}");
        }
    }
}

#[test]
fn odd_input_does_not_panic() {
    for s in [
        "", "\t", "|", "||", "| |\n| |", "-", "•", "1.", "#", "```", "~~~\n", "[ ]", "a\tb", "\u{FEFF}",
        "😀\t😀\n😀\t😀", "    ", ">\n>", "<", "http://", "www.", "@", "a@b.c", "(1)", "((1)) x",
        "=====\n=====", "→", "• ☐", "ÆØÅ\n====", "a\u{00A0}\u{00A0}\u{00A0}", "\r\r\r", "z) zz\ny) yy",
        "https://ü.example/ø", "1)\n2)", "\t\t\t", "  -  ", "\u{200B}\n\u{200B}",
    ] {
        let _ = autoformat(s);
        let _ = autoformat_part(s, false);
        let _ = format_paste(s, s);
    }
}

#[test]
fn preserves_zwj_fenced_code_gfm_tables_and_loose_lists() {
    assert_eq!(fmt("👩\u{200D}💻\n"), "👩\u{200D}💻\n");
    let fenced = "```sh\n# comment   \n```\n\nHeading\n\nBody text long enough to count as prose here.\n";
    assert_eq!(fmt(fenced), "```sh\n# comment   \n```\n\n## Heading\n\nBody text long enough to count as prose here.\n");

    let gfm_table = "a | b\n---|---\n1 | 2\n";
    assert_eq!(fmt(gfm_table), gfm_table);

    let loose_list = "1. First\n\n2. Second\n\nClosing paragraph.\n";
    assert_eq!(fmt(loose_list), loose_list);

    assert_eq!(fmt("See mailto:ann@example.org and ```https://example.com```."), "See mailto:ann@example.org and ```https://example.com```.");
    let unclosed = "```sh\ncode\n";
    assert_eq!(fmt(unclosed), unclosed);
    // An unclosed 3-backtick run must not match a shorter trailing backtick run as code.
    assert_eq!(fmt("See ```https://example.com ``"), "See ```<https://example.com> ``");
    // A trailing unclosed backtick after `[` must not break earlier closed code spans.
    assert_eq!(fmt("`https://example.com` [a] `"), "`https://example.com` [a] `");
    // Escaped backticks must not swallow a following code span or step inside UTF-8 chars.
    assert_eq!(fmt(r"See \` and `https://example.com`"), r"See \` and `https://example.com`");
    assert_eq!(fmt(r"\` https://example.com \` [a]"), r"\` <https://example.com> \` [a]");
    assert_eq!(fmt(r"\`https://example.com\` [a]"), format!("{} [a]", fmt(r"\`https://example.com\`")));
    assert_eq!(fmt(r"Path \é `https://example.com`"), r"Path \é `https://example.com`");
}
