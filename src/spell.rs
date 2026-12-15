//! Spell checking with Hunspell dictionaries. English (US) and Danish are built in.
//!
//! Only prose is checked: code, links' addresses, HTML, URLs, file names, e-mail addresses,
//! words with digits and words with capitals inside (acronyms, `camelCase`, product names)
//! are skipped.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use spellbook::Dictionary;

/// A built-in dictionary.
pub struct Language {
    /// Hunspell's name for it, stored in the settings.
    pub code: &'static str,
    pub name: &'static str,
    aff: &'static str,
    dic: &'static str,
}

pub const LANGUAGES: &[Language] = &[
    Language {
        code: "en_US",
        name: "English (US)",
        aff: include_str!("../dictionaries/en_US.aff"),
        dic: include_str!("../dictionaries/en_US.dic"),
    },
    Language {
        code: "da_DK",
        name: "Danish",
        aff: include_str!("../dictionaries/da_DK.aff"),
        dic: include_str!("../dictionaries/da_DK.dic"),
    },
];

/// The languages to check when the user hasn't chosen: English, plus the system's language if
/// a dictionary for it is built in or installed (`installed`).
pub fn default_languages(installed: &[String]) -> Vec<String> {
    let mut codes = vec!["en_US".to_owned()];
    let Some(locale) = sys_locale::get_locale() else { return codes };
    let lang = locale.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    let builtin = LANGUAGES.iter().find(|l| l.code.split('_').next() == Some(lang.as_str())).map(|l| l.code.to_owned());
    // Of the installed ones, the best match for the region (de-AT: German (Austria)).
    let downloaded = crate::dictionaries::for_locale(&locale)
        .into_iter()
        .map(|d| d.code.to_owned())
        .find(|code| installed.contains(code))
        .or_else(|| installed.iter().find(|c| c.to_lowercase().split(['_', '-']).next() == Some(lang.as_str())).cloned());
    if let Some(code) = builtin.or(downloaded)
        && !codes.contains(&code)
    {
        codes.push(code);
    }
    codes
}

/// The dictionaries for some languages. A word is correct if any of them knows it.
pub struct Speller {
    dicts: Vec<Dictionary>,
}

impl Speller {
    /// Load the dictionaries for `codes`: built-in ones, or ones installed in `store`. (This
    /// takes a moment: do it on a background thread.)
    pub fn load(codes: &[String], store: Option<&crate::dictionaries::Store>) -> Self {
        let dicts = codes
            .iter()
            .filter_map(|code| {
                let result = match LANGUAGES.iter().find(|l| l.code == code) {
                    Some(l) => Dictionary::new(l.aff, l.dic).map_err(|e| e.to_string()),
                    None => match store.and_then(|s| s.read(code)) {
                        Some((aff, dic)) => Dictionary::new(&aff, &dic).map_err(|e| e.to_string()),
                        None => Err("not installed".to_owned()),
                    },
                };
                result.map_err(|e| log::warn!("Could not load the {code} dictionary: {e}")).ok()
            })
            .collect();
        Self { dicts }
    }

    pub fn is_empty(&self) -> bool {
        self.dicts.is_empty()
    }

    fn check(&self, word: &str) -> bool {
        let word = word.replace('’', "'");
        self.dicts.iter().any(|d| d.check(&word))
    }

    /// Up to `max` suggestions for a misspelled word, best first (from each language in turn).
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        let curly = word.contains('’');
        let plain = word.replace('’', "'");
        let lists: Vec<Vec<String>> = self
            .dicts
            .iter()
            .map(|d| {
                let mut out = Vec::new();
                d.suggest(&plain, &mut out);
                out
            })
            .collect();
        let mut result: Vec<String> = Vec::new();
        for i in 0..lists.iter().map(Vec::len).max().unwrap_or(0) {
            for list in &lists {
                if let Some(s) = list.get(i) {
                    let s = if curly { s.replace('\'', "’") } else { s.clone() };
                    if !result.contains(&s) {
                        result.push(s);
                    }
                }
            }
        }
        result.truncate(max);
        result
    }
}

/// Checks documents, remembering the answer for each word (typing re-checks everything).
pub struct SpellCheck {
    speller: Arc<Speller>,
    /// Words the user added or chose to ignore, in lower case.
    allowed: HashSet<String>,
    memo: HashMap<String, bool>,
}

impl SpellCheck {
    pub fn new(speller: Speller, allowed: impl IntoIterator<Item = String>) -> Self {
        Self { speller: Arc::new(speller), allowed: allowed.into_iter().map(|w| w.to_lowercase()).collect(), memo: HashMap::new() }
    }

    pub fn speller(&self) -> &Arc<Speller> {
        &self.speller
    }

    pub fn is_correct(&mut self, word: &str) -> bool {
        if let Some(&ok) = self.memo.get(word) {
            return ok;
        }
        let ok = self.allowed.contains(&word.to_lowercase()) || self.speller.check(word);
        self.memo.insert(word.to_owned(), ok);
        ok
    }

    /// Accept `word` from now on (added to the dictionary or ignored).
    pub fn allow(&mut self, word: &str) {
        self.allowed.insert(word.to_lowercase());
        self.memo.retain(|w, _| w.to_lowercase() != word.to_lowercase());
    }

    /// Byte ranges of the misspelled words in a Markdown document.
    pub fn misspelled(&mut self, markdown: &str) -> Vec<Range<usize>> {
        if self.speller.is_empty() {
            return Vec::new(); // no language chosen
        }
        words(markdown).into_iter().filter(|r| !self.is_correct(&markdown[r.clone()])).collect()
    }
}

/// Byte ranges of the words worth checking in a Markdown document, in order.
pub fn words(markdown: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    // Inside code blocks and autolinks (<https://…>) nothing is prose.
    let mut skip_depth = 0usize;
    // For each open link: is it an autolink?
    let mut links: Vec<bool> = Vec::new();
    for (event, range) in Parser::new_ext(markdown, crate::export::markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => skip_depth += 1,
            Event::End(TagEnd::CodeBlock) => skip_depth = skip_depth.saturating_sub(1),
            Event::Start(Tag::Link { link_type, .. }) => {
                let auto = matches!(link_type, LinkType::Autolink | LinkType::Email);
                links.push(auto);
                skip_depth += usize::from(auto);
            }
            Event::End(TagEnd::Link) => {
                if links.pop() == Some(true) {
                    skip_depth = skip_depth.saturating_sub(1);
                }
            }
            Event::Text(_) if skip_depth == 0 => words_in(&markdown[range.clone()], range.start, &mut out),
            _ => {}
        }
    }
    out
}

/// Add the checkable words in `text` (which starts at byte `offset` of the document).
fn words_in(text: &str, offset: usize, out: &mut Vec<Range<usize>>) {
    let mut chunk_start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if c.is_whitespace() {
            if let Some(start) = chunk_start.take() {
                let chunk = &text[start..i];
                if !skip_chunk(chunk) {
                    words_in_chunk(chunk, offset + start, out);
                }
            }
        } else if chunk_start.is_none() {
            chunk_start = Some(i);
        }
    }
}

/// Addresses, paths, file names, code-like and markup-like text aren't prose.
fn skip_chunk(chunk: &str) -> bool {
    if chunk.contains("://")
        || chunk.starts_with("www.")
        || chunk.contains(['@', '/', '\\', '_', '&', '=', '#', '{', '}', '<', '>', '|', '$', '%', '+', '~', '^'])
    {
        return true;
    }
    // A dot between letters or digits: a file name, domain or abbreviation (e.g., readme.md).
    let chars: Vec<char> = chunk.chars().collect();
    chars.windows(3).any(|w| w[1] == '.' && w[0].is_alphanumeric() && w[2].is_alphanumeric())
}

fn words_in_chunk(chunk: &str, offset: usize, out: &mut Vec<Range<usize>>) {
    let chars: Vec<(usize, char)> = chunk.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].1.is_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        // A run of letters and digits, with apostrophes inside (don't, it’s).
        while i < chars.len()
            && (chars[i].1.is_alphanumeric()
                || (matches!(chars[i].1, '\'' | '’') && chars.get(i + 1).is_some_and(|(_, c)| c.is_alphabetic())))
        {
            i += 1;
        }
        let word: Vec<char> = chars[start..i].iter().map(|&(_, c)| c).collect();
        let checkable = word.len() >= 2
            && !word.iter().any(|c| c.is_numeric())
            && !word.iter().skip(1).any(|c| c.is_uppercase());
        if checkable {
            let end = chars.get(i).map_or(chunk.len(), |&(b, _)| b);
            out.push(offset + chars[start].0..offset + end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word_list(md: &str) -> Vec<&str> {
        words(md).into_iter().map(|r| &md[r]).collect()
    }

    #[test]
    fn finds_prose_words_only() {
        let md = "# Hello world\n\nSome **bold** and _it_ text, don't stop.\n\n\
                  `code here` and\n\n```\nfn main() {}\n```\n\n\
                  [link text](https://example.com/page) <https://auto.link> mail@example.com\n\n\
                  see readme.md or C:\\docs\\file or www.example.com, e.g. here\n\n\
                  HTML dotMDpad camelCase snake_case 3rd x2 A I\n\n\
                  | cell one | cell two |\n|---|---|\n| æble | øl |\n\n<div>html block</div>\n\n- [ ] task item\n";
        assert_eq!(
            word_list(md),
            [
                "Hello", "world", "Some", "bold", "and", "it", "text", "don't", "stop", "and", "link", "text", "see",
                "or", "or", "here", "cell", "one", "cell", "two", "æble", "øl", "task", "item"
            ]
        );
    }

    #[test]
    fn curly_apostrophes_and_ranges() {
        let md = "It’s “quoted” (word).";
        assert_eq!(word_list(md), ["It’s", "quoted", "word"]);
        for r in words(md) {
            assert!(md.is_char_boundary(r.start) && md.is_char_boundary(r.end));
        }
    }

    #[test]
    fn checks_english_and_danish() {
        let t = std::time::Instant::now();
        let speller = Speller::load(&["en_US".to_owned(), "da_DK".to_owned()], None);
        eprintln!("loaded dictionaries in {:?}", t.elapsed());
        assert!(!speller.is_empty());
        let mut check = SpellCheck::new(speller, ["Ladegaard".to_owned()]);
        for ok in ["hello", "Hello", "don't", "it’s", "æble", "kommunikationsafdelingen", "ladegaard", "Ladegaard"] {
            assert!(check.is_correct(ok), "{ok} should be correct");
        }
        for bad in ["helo", "recieve", "æblle"] {
            assert!(!check.is_correct(bad), "{bad} should be wrong");
        }
        let md = "This is a tset of the speling checker, with `badd code` ignored.";
        let wrong: Vec<&str> = check.misspelled(md).into_iter().map(|r| &md[r]).collect();
        assert_eq!(wrong, ["tset", "speling"]);
        check.allow("Tset");
        let wrong: Vec<&str> = check.misspelled(md).into_iter().map(|r| &md[r]).collect();
        assert_eq!(wrong, ["speling"]);

        let suggestions = check.speller().suggest("speling", 5);
        assert!(suggestions.iter().any(|s| s == "spelling"), "{suggestions:?}");
        assert!(suggestions.len() <= 5);
        let suggestions = check.speller().suggest("does’nt", 8);
        assert!(suggestions.iter().all(|s| !s.contains('\'')), "curly apostrophes stay curly: {suggestions:?}");
    }

    #[test]
    fn default_languages_include_english() {
        let langs = default_languages(&[]);
        assert_eq!(langs[0], "en_US");
        assert!(langs.iter().all(|c| LANGUAGES.iter().any(|l| l.code == c)));
    }
}
