// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/LivePreviewController.java (MATCHES_LIMIT)
// - platform/lang-impl/src/com/intellij/find/FindModel.java (the options)
// - platform/lang-impl/src/com/intellij/find/impl/FindManagerBase.java (getStringToReplace)
// - platform/lang-impl/src/com/intellij/find/impl/CommentsAndLiteralsSearcher.java
// - platform/lang-impl/src/com/intellij/find/impl/FindExceptCommentsOrLiteralsData.java
// - platform/lang-impl/src/com/intellij/find/impl/PreserveCaseUtil.java

//! Searching a document as the editor's find bar does: plain text or a regular expression, with or
//! without case, optionally whole words only.

use regex::{Regex, RegexBuilder};

use crate::document::Document;

/// `LivePreviewController.MATCHES_LIMIT`: the most matches a live search looks for.
pub const MATCHES_LIMIT: usize = 10_000;

/// Where in a file's syntax matches count (`FindModel.SearchContext`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchContext {
    #[default]
    Any,
    InComments,
    InStringLiterals,
    ExceptComments,
    ExceptStringLiterals,
    ExceptCommentsAndStringLiterals,
}

impl SearchContext {
    /// In the order the filter popups list them.
    pub const ALL: [Self; 6] = [
        Self::Any,
        Self::InComments,
        Self::InStringLiterals,
        Self::ExceptComments,
        Self::ExceptStringLiterals,
        Self::ExceptCommentsAndStringLiterals,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_words: bool,
    pub regex: bool,
    /// Replacements take the case of the text they replace (`FindModel.isPreserveCase`).
    pub preserve_case: bool,
    pub context: SearchContext,
}

/// A compiled search.
pub struct Search {
    regex: Regex,
    options: SearchOptions,
}

impl Search {
    /// `None` for an empty query; an error for an invalid regular expression.
    pub fn new(query: &str, options: SearchOptions) -> Option<Result<Self, String>> {
        if query.is_empty() {
            return None;
        }
        let pattern = if options.regex { query.to_owned() } else { regex::escape(query) };
        let pattern = if options.whole_words { format!(r"\b(?:{pattern})\b") } else { pattern };
        Some(
            RegexBuilder::new(&pattern)
                .case_insensitive(!options.case_sensitive)
                .multi_line(true)
                .build()
                .map(|regex| Self { regex, options })
                .map_err(|error| error.to_string()),
        )
    }

    /// The matches as character ranges, at most `limit`.
    pub fn find_all(&self, document: &Document, limit: usize) -> Vec<(usize, usize)> {
        let text = document.contents();
        let characters = |(start, end)| (document.byte_to_char(start), document.byte_to_char(end));
        let (comments, strings) = match self.options.context {
            SearchContext::Any => {
                return self
                    .regex
                    .find_iter(&text)
                    .filter(|m| !m.is_empty())
                    .take(limit)
                    .map(|m| characters((m.start(), m.end())))
                    .collect();
            }
            context @ (SearchContext::InComments | SearchContext::InStringLiterals) => {
                let in_tokens = self.find_in_tokens(document, &text, context == SearchContext::InComments, limit);
                return in_tokens.into_iter().map(characters).collect();
            }
            SearchContext::ExceptComments => (true, false),
            SearchContext::ExceptStringLiterals => (false, true),
            SearchContext::ExceptCommentsAndStringLiterals => (true, true),
        };
        // `FindExceptCommentsOrLiteralsData`: the matches found inside the excluded tokens are
        // skipped, so one that only starts or ends in such a token stays.
        let mut skip = Vec::new();
        for (excluded, in_comments) in [(comments, true), (strings, false)] {
            if excluded {
                skip.extend(self.find_in_tokens(document, &text, in_comments, usize::MAX));
            }
        }
        skip.sort_unstable();
        let skipped = |start: usize, end: usize| {
            // The nearest range starting at or before the match, and those further back while they
            // still reach it (`test`).
            let before = skip.partition_point(|range| range.0 <= start);
            for &(skip_start, skip_end) in skip[..before].iter().rev() {
                if skip_start <= start && (start <= skip_end || skip_end >= end) {
                    return true;
                }
                if skip_end <= start {
                    break;
                }
            }
            false
        };
        let mut matches = Vec::new();
        let mut from = 0;
        while matches.len() < limit
            && let Some(found) = self.regex.find_at(&text, from)
        {
            // `findStringLoop`: on from the next character after a match that doesn't count.
            let next = |at: usize| at + text[at..].chars().next().map_or(1, char::len_utf8);
            if found.is_empty() || skipped(found.start(), found.end()) {
                from = next(found.start());
            } else {
                matches.push(characters((found.start(), found.end())));
                from = found.end();
            }
            if from > text.len() {
                break;
            }
        }
        matches
    }

    /// `CommentsAndLiteralsSearcher`: the matches inside the comments or the string literals of
    /// `text`, `document`'s, in bytes. A match is looked for in each token by itself; a file in no
    /// known language has none.
    fn find_in_tokens(&self, document: &Document, text: &str, in_comments: bool, limit: usize) -> Vec<(usize, usize)> {
        // Reading the syntax costs far more than looking for the text: not for a file without it.
        // A regular expression can match a token without matching the text (`^`).
        if !self.options.regex && !self.regex.is_match(text) {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for token in if in_comments { document.comments() } else { document.string_literals() } {
            let (mut start, mut end) = (token.start, token.end);
            // The quotes aren't searched.
            if !in_comments && let Some(quote @ (b'"' | b'\'')) = text.as_bytes().get(start).copied() {
                while start < end && text.as_bytes()[start] == quote {
                    start += 1;
                    if start < end && text.as_bytes()[end - 1] == quote {
                        end -= 1;
                    }
                }
            }
            for found in self.regex.find_iter(&text[start..end]).filter(|found| !found.is_empty()) {
                if matches.len() == limit {
                    return matches;
                }
                matches.push((start + found.start(), start + found.end()));
            }
        }
        matches
    }

    pub fn options(&self) -> SearchOptions {
        self.options
    }

    /// `FindPopupPanel.getValidationInfo`: a regular expression that matches the empty string,
    /// unless it looks for a line's start or end.
    pub fn matches_empty(&self, query: &str) -> bool {
        self.options.regex && self.regex.find("").is_some() && !query.ends_with('$') && !query.starts_with('^')
    }

    /// What is wrong with a replace text, if anything.
    pub fn validate_replacement(&self, replace: &str) -> Result<(), String> {
        if self.options.regex { crate::replacement::validate(&self.regex, replace) } else { Ok(()) }
    }

    /// The replacements of matches in `document`.
    pub fn replacer<'a>(&'a self, document: &'a Document) -> Replacer<'a> {
        let text = if self.options.regex { document.contents() } else { String::new() };
        Replacer { search: self, document, text }
    }
}

/// What matches in a document are replaced by.
pub struct Replacer<'a> {
    search: &'a Search,
    document: &'a Document,
    /// The document's text, for a regular expression.
    text: String,
}

impl Replacer<'_> {
    /// `FindManagerBase.getStringToReplace` for the match at `start..end` (characters): the replace
    /// text, by [`crate::replacement`]'s rules for a regular expression; none when it isn't found
    /// there any more, an error when the text is malformed.
    pub fn replacement(&self, start: usize, end: usize, replace: &str) -> Result<Option<String>, String> {
        let options = self.search.options;
        let replacement = if options.regex {
            let Some(captures) = self.search.regex.captures_at(&self.text, self.document.char_to_byte(start)) else { return Ok(None) };
            crate::replacement::create_replacement(&self.search.regex, &captures, replace)?
        } else {
            replace.to_owned()
        };
        // `ide.find.word.based.preserve.case` is on by default, so `PreserveCaseUtil.applyCase`.
        Ok(Some(if options.preserve_case { apply_case(&self.document.text(start, end), &replacement) } else { replacement }))
    }
}

/// `PreserveCaseUtil.applyCase`: each word of `replacement` takes the case of the word of `found`
/// at the same place, the last one for any words beyond.
pub fn apply_case(found: &str, replacement: &str) -> String {
    if found.is_empty() || replacement.is_empty() {
        return replacement.to_owned();
    }
    let words = collect_words(found);
    if words.is_empty() {
        return replacement.to_owned();
    }
    let mut result = String::new();
    let mut index = 0;
    let mut word = String::new();
    for c in replacement.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            if !word.is_empty() {
                build_word(&word, analyze(&words[index]), &mut result);
                word.clear();
                if index < words.len() - 1 {
                    index += 1;
                }
            }
            result.push(c);
        }
    }
    if !word.is_empty() {
        build_word(&word, analyze(&words[index]), &mut result);
    }
    result
}

/// `PreserveCaseUtil.WordCase`: all letters upper case, all lower case, and whether the first is
/// upper case. With no letters, both of the first two hold.
#[derive(Clone, Copy)]
struct WordCase {
    upper: bool,
    lower: bool,
    capitalized: bool,
}

fn analyze(word: &str) -> WordCase {
    let mut case = WordCase { upper: true, lower: true, capitalized: true };
    for c in word.chars().filter(|c| c.is_alphabetic()) {
        let (u, l) = (c.is_uppercase(), c.is_lowercase());
        if case.upper && case.lower {
            case.capitalized = u;
        }
        case.upper &= u;
        case.lower &= l;
    }
    case
}

fn collect_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

fn build_word(word: &str, found: WordCase, result: &mut String) {
    if found.upper && found.lower {
        // No letters seen.
        result.push_str(word);
        return;
    }
    let replacement = analyze(word);
    if found.upper {
        if replacement.upper {
            result.push_str(word);
        } else {
            result.push_str(&word.to_uppercase());
        }
        return;
    }
    let mut prev_is_word_char = false;
    for c in word.chars() {
        if c.is_alphabetic() {
            if !prev_is_word_char {
                if found.lower || !found.capitalized {
                    result.extend(c.to_lowercase());
                } else {
                    result.extend(c.to_uppercase());
                }
                prev_is_word_char = true;
            } else if replacement.upper {
                result.extend(c.to_lowercase());
            } else {
                result.push(c);
            }
        } else {
            prev_is_word_char = c.is_numeric();
            result.push(c);
        }
    }
}

/// The occurrence to show first: the first match at or after `from` (a character index),
/// wrapping to the first.
pub fn first_from(matches: &[(usize, usize)], from: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|(start, _)| *start >= from).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, query: &str, options: SearchOptions) -> Vec<(usize, usize)> {
        let document = Document::from_text(text);
        Search::new(query, options).unwrap().unwrap().find_all(&document, MATCHES_LIMIT)
    }

    #[test]
    fn plain_text_ignores_case_by_default() {
        assert_eq!(find("Jolt jolt JOLT", "jolt", SearchOptions::default()), vec![(0, 4), (5, 9), (10, 14)]);
        let case = SearchOptions { case_sensitive: true, ..Default::default() };
        assert_eq!(find("Jolt jolt JOLT", "jolt", case), vec![(5, 9)]);
    }

    #[test]
    fn whole_words_and_regex() {
        let words = SearchOptions { whole_words: true, ..Default::default() };
        assert_eq!(find("cat concat cat.", "cat", words), vec![(0, 3), (11, 14)]);
        let regex = SearchOptions { regex: true, ..Default::default() };
        assert_eq!(find("a1 b22 c333", r"\d+", regex), vec![(1, 2), (4, 6), (8, 11)]);
        assert!(Search::new("(", regex).unwrap().is_err());
    }

    #[test]
    fn contexts() {
        // "x" in a comment, a string, code, a string with an escape, and a raw string.
        let text = "// é x\nlet a = \"x\"; x;\nlet b = \"\\n x\";\n";
        let mut document = Document::from_text(text);
        let in_context = |document: &Document, query: &str, context| {
            Search::new(query, SearchOptions { context, ..Default::default() }).unwrap().unwrap().find_all(document, MATCHES_LIMIT)
        };
        // A file in no known language has no comments or strings.
        assert!(in_context(&document, "x", SearchContext::InComments).is_empty());
        assert_eq!(in_context(&document, "x", SearchContext::ExceptComments).len(), 4);
        document.set_language(std::path::Path::new("a.rs"));
        let (comment, string, code, escaped) = ((5, 6), (16, 17), (20, 21), (35, 36));
        assert_eq!(in_context(&document, "x", SearchContext::Any), [comment, string, code, escaped]);
        assert_eq!(in_context(&document, "x", SearchContext::InComments), [comment]);
        assert_eq!(in_context(&document, "x", SearchContext::InStringLiterals), [string, escaped]);
        assert_eq!(in_context(&document, "x", SearchContext::ExceptComments), [string, code, escaped]);
        assert_eq!(in_context(&document, "x", SearchContext::ExceptStringLiterals), [comment, code]);
        assert_eq!(in_context(&document, "x", SearchContext::ExceptCommentsAndStringLiterals), [code]);
        // The quotes are no part of what is searched, so a match with them isn't in the string.
        assert!(in_context(&document, "\"x\"", SearchContext::InStringLiterals).is_empty());
        assert_eq!(in_context(&document, "\"x\"", SearchContext::ExceptStringLiterals), [(15, 18)]);
    }

    #[test]
    fn ranges_are_characters() {
        assert_eq!(find("é😀x é", "é", SearchOptions::default()), vec![(0, 1), (4, 5)]);
    }

    #[test]
    fn regex_replacement_expands_groups() {
        let document = Document::from_text("key = value");
        let search = Search::new(r"(\w+) = (\w+)", SearchOptions { regex: true, ..Default::default() }).unwrap().unwrap();
        assert_eq!(search.replacer(&document).replacement(0, 11, "$2 = $1"), Ok(Some("value = key".into())));
    }

    #[test]
    fn regex_replacement_sees_what_is_around_the_match() {
        let document = Document::from_text("é scat");
        let search = Search::new(r"\B(c)at$", SearchOptions { regex: true, ..Default::default() }).unwrap().unwrap();
        assert_eq!(search.replacer(&document).replacement(3, 6, "$1ub"), Ok(Some("cub".into())));
        assert!(search.replacer(&document).replacement(3, 6, "$2").is_err());
    }

    #[test]
    fn preserves_case_word_by_word() {
        assert_eq!(apply_case("Foo", "bar"), "Bar");
        assert_eq!(apply_case("FOO", "bar"), "BAR");
        assert_eq!(apply_case("foo", "BAR"), "bar");
        assert_eq!(apply_case("fooBar", "bazQux"), "bazQux");
        assert_eq!(apply_case("Foo_BAR", "one_two"), "One_TWO");
        assert_eq!(apply_case("Foo", "one two"), "One Two");
        assert_eq!(apply_case("123", "abc"), "abc");
    }

    #[test]
    fn first_occurrence_after_the_caret_wraps() {
        let matches = [(0, 1), (5, 6), (9, 10)];
        assert_eq!(first_from(&matches, 4), Some(1));
        assert_eq!(first_from(&matches, 10), Some(0));
    }
}
