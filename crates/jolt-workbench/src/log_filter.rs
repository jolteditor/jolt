// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/TextFilterModel.kt (setFilterText)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogFilters.kt (fromPattern, fromHash, fromPatternsList)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogTextFilters.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogTextFilterImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/VcsLogFiltererImpl.kt (applyHashFilter)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUtil.java (GIT_HASH_REGEX, isRegexp)

//! The log's text filter: a text that isn't blank filters the commits by their whole message, and
//! one made of hashes shows the commits they start, and those whose message mentions them, first.

use std::ops::Range;

use jolt_git::Commit;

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
            && let Ok(regex) = regex::RegexBuilder::new(text).case_insensitive(!match_case).build()
        {
            return Self::Regex(regex);
        }
        Self::Plain { text: text.to_owned(), match_case }
    }

    /// `fromPatternsList`, case ignored.
    fn from_patterns(patterns: Vec<String>) -> Self {
        match <[String; 1]>::try_from(patterns) {
            Ok([single]) => Self::from_pattern(&single, false, false),
            Err(patterns) => Self::Patterns { patterns, match_case: false },
        }
    }

    pub(crate) fn matches(&self, message: &str) -> bool {
        !self.matching_ranges(message).is_empty()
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

/// `TextFilterModel.setFilterText` through `VcsLogFiltererImpl`: no filter for a blank text; for
/// hashes, the commits they start and those whose message mentions one, when there are any
/// (`applyHashFilter`, with `vcs.log.filter.messages.by.hash`); otherwise the commits whose
/// message has the text. Also the filter whose matches the table highlights.
pub(crate) fn filter(commits: &[Commit], text: &str, regex: bool, match_case: bool) -> (Vec<Commit>, Option<TextFilter>) {
    if text.trim().is_empty() {
        return (commits.to_vec(), None);
    }
    if let Some(hashes) = hashes(text) {
        let lower: Vec<String> = hashes.iter().map(|hash| hash.to_ascii_lowercase()).collect();
        let by_text = TextFilter::from_patterns(hashes);
        let matched: Vec<Commit> = commits
            .iter()
            .filter(|commit| lower.iter().any(|hash| commit.hash.starts_with(hash.as_str())) || by_text.matches(&commit.message))
            .cloned()
            .collect();
        if !matched.is_empty() {
            return (matched, Some(by_text));
        }
    }
    let filter = TextFilter::from_pattern(text, regex, match_case);
    let matched = commits.iter().filter(|commit| filter.matches(&commit.message)).cloned().collect();
    (matched, Some(filter))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, message: &str) -> Commit {
        Commit {
            hash: hash.into(),
            parents: Vec::new(),
            author: String::new(),
            author_email: String::new(),
            author_time: 0,
            committer: String::new(),
            committer_email: String::new(),
            commit_time: 0,
            subject: message.lines().next().unwrap_or_default().into(),
            message: message.into(),
        }
    }

    #[test]
    fn matches_the_whole_message_ignoring_case() {
        let commits = [commit("aaaaaaaa", "Fix\n\nThe Parser bug"), commit("bbbbbbbb", "Other")];
        let (shown, _) = filter(&commits, "parser", false, false);
        assert_eq!(shown.len(), 1);
        assert!(filter(&commits, "parser", false, true).0.is_empty());
        // The text is kept as typed, spaces too.
        assert!(filter(&commits, " Other", false, false).0.is_empty());
    }

    #[test]
    fn hashes_show_their_commits_and_mentions() {
        let commits = [commit("abcdef0123", "One"), commit("1234567890", "Reverts abcdef0"), commit("ffffffff00", "Two")];
        let (shown, _) = filter(&commits, "ABCDEF0", false, false);
        assert_eq!(shown.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(), ["One", "Reverts abcdef0"]);
        // Too short for a hash: a text filter.
        assert!(hashes("abcdef").is_none());
        assert!(filter(&commits, "abcdef", false, false).0.len() == 1);
    }

    #[test]
    fn a_regular_expression_only_when_it_looks_like_one() {
        assert!(matches!(TextFilter::from_pattern("a.b", true, false), TextFilter::Regex(_)));
        assert!(matches!(TextFilter::from_pattern("ab", true, false), TextFilter::Plain { .. }));
        assert!(matches!(TextFilter::from_pattern("a(b", true, false), TextFilter::Plain { .. }));
        assert_eq!(TextFilter::from_pattern("ab", false, false).matching_ranges("xABxab"), vec![1..3, 4..6]);
    }
}
