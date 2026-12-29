// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/TextFilterModel.kt (setFilterText)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogFilters.kt (fromPattern, fromHash, fromPatternsList)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogTextFilters.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogTextFilterImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUtil.java (GIT_HASH_REGEX, isRegexp)

//! The log's text filter: a text that isn't blank filters the commits by their whole message, and
//! one made of hashes shows the commits they start, and those whose message mentions them, first.

use std::ops::Range;

/// `VcsLogTextFilter`: what a commit's message must hold.
#[derive(Debug, Clone)]
pub(crate) enum TextFilter {
    /// `VcsLogTextFilterImpl`: the text, case ignored unless matched.
    Plain { text: String, match_case: bool },
    /// `VcsLogRegexTextFilter`: a regular expression found anywhere in it.
    Regex(regex::Regex),
    /// `VcsLogMultiplePatternsTextFilter`: any of the texts.
    Patterns { patterns: Vec<String>, match_case: bool },
}

/// `VcsLogUtil.isRegexp`: a text with any of the regular expressions' special characters.
pub(crate) fn is_regexp(text: &str) -> bool {
    text.chars().any(|ch| "()[]{}.*?+^$\\|".contains(ch))
}

/// Whether two characters are equal ignoring case, as Kotlin's `equals(ignoreCase = true)` has
/// it: by their upper case, then their lower case.
fn same_ignoring_case(a: char, b: char) -> bool {
    a == b || a.to_uppercase().eq(b.to_uppercase()) || a.to_lowercase().eq(b.to_lowercase())
}

/// The byte ranges where `pattern` is in `text`, one after another (`findMatchingRange`).
fn plain_ranges(text: &str, pattern: &str, match_case: bool) -> Vec<Range<usize>> {
    let pattern: Vec<char> = pattern.chars().collect();
    if pattern.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i + pattern.len() <= chars.len() {
        let matches =
            pattern.iter().enumerate().all(|(k, &p)| if match_case { chars[i + k].1 == p } else { same_ignoring_case(chars[i + k].1, p) });
        if matches {
            let start = chars[i].0;
            let end = chars.get(i + pattern.len()).map_or(text.len(), |(byte, _)| *byte);
            ranges.push(start..end);
            i += pattern.len();
        } else {
            i += 1;
        }
    }
    ranges
}

impl TextFilter {
    /// `VcsLogFilterObject.fromPattern`: a regular expression when allowed and the text looks
    /// like one and compiles, the text itself otherwise.
    pub(crate) fn from_pattern(text: &str, regex_allowed: bool, match_case: bool) -> Self {
        if regex_allowed
            && is_regexp(text)
            // Line by line, as git matches, which IntelliJ mostly asks; its own check takes the message as one.
            && let Ok(regex) = regex::RegexBuilder::new(text).case_insensitive(!match_case).multi_line(true).build()
        {
            return Self::Regex(regex);
        }
        Self::Plain { text: text.to_owned(), match_case }
    }

    /// `fromPatternsList`, case ignored.
    pub(crate) fn from_patterns(patterns: Vec<String>) -> Self {
        match <[String; 1]>::try_from(patterns) {
            Ok([single]) => Self::from_pattern(&single, false, false),
            Err(patterns) => Self::Patterns { patterns, match_case: false },
        }
    }

    pub(crate) fn matches(&self, message: &str) -> bool {
        match self {
            // Also where what it finds is empty.
            Self::Regex(regex) => regex.is_match(message),
            _ => !self.matching_ranges(message).is_empty(),
        }
    }

    /// `VcsLogTextFilterWithMatches.matchingRanges`: the byte ranges of the matches in `text`.
    pub(crate) fn matching_ranges(&self, text: &str) -> Vec<Range<usize>> {
        match self {
            Self::Plain { text: pattern, match_case } => plain_ranges(text, pattern, *match_case),
            Self::Regex(regex) => regex.find_iter(text).filter(|m| !m.is_empty()).map(|m| m.range()).collect(),
            Self::Patterns { patterns, match_case } => {
                let mut ranges: Vec<Range<usize>> = patterns.iter().flat_map(|pattern| plain_ranges(text, pattern, *match_case)).collect();
                ranges.sort_by_key(|range| range.start);
                ranges
            }
        }
    }
}

/// `VcsLogFilterObject.fromHash`: the words of `text` (split at whitespace, commas and
/// semicolons) when every one is a hash, 7 to 64 hexadecimal digits (`GIT_HASH_REGEX`).
pub(crate) fn hashes(text: &str) -> Option<Vec<String>> {
    let words: Vec<String> =
        text.split(|ch: char| ch == ',' || ch == ';' || ch.is_whitespace()).filter(|word| !word.is_empty()).map(str::to_owned).collect();
    let is_hash = |word: &String| (7..=64).contains(&word.len()) && word.chars().all(|ch| ch.is_ascii_hexdigit());
    (!words.is_empty() && words.iter().all(is_hash)).then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_whole_message_ignoring_case() {
        let matches = |text: &str, match_case| TextFilter::from_pattern(text, false, match_case).matches("Fix\n\nThe Parser bug");
        assert!(matches("parser", false));
        assert!(!matches("parser", true));
        assert!(!matches(" Fix", false), "the text is kept as typed, spaces too");
    }

    #[test]
    fn hashes_are_seven_digits_or_more() {
        assert_eq!(hashes("ABCDEF0, 1234567"), Some(vec!["ABCDEF0".to_owned(), "1234567".to_owned()]));
        assert_eq!(hashes("abcdef"), None);
        assert_eq!(hashes("abcdef0 fix"), None);
        assert!(TextFilter::from_patterns(vec!["ABCDEF0".to_owned(), "1234567".to_owned()]).matches("Reverts abcdef0"));
    }

    #[test]
    fn a_regular_expression_only_when_it_looks_like_one() {
        assert!(matches!(TextFilter::from_pattern("a.b", true, false), TextFilter::Regex(_)));
        assert!(matches!(TextFilter::from_pattern("ab", true, false), TextFilter::Plain { .. }));
        assert!(matches!(TextFilter::from_pattern("a(b", true, false), TextFilter::Plain { .. }));
        assert_eq!(TextFilter::from_pattern("ab", false, false).matching_ranges("xABxab"), vec![1..3, 4..6]);
    }
}
