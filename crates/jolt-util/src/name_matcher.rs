// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/MinusculeMatcherImpl.kt
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/MinusculeMatcher.kt
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/NameUtil.java (buildMatcher, MatcherBuilder)
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/FixingLayoutMatcher.kt
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/MatcherWithFallback.kt
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/PlatformKeyboardLayoutConverter.kt
// - platform/util/text-matching/src/com/intellij/psi/codeStyle/PreferStartMatchMatcherWrapper.kt
// - platform/util/text-matching/src/com/intellij/util/text/matching/MatchingMode.kt
// - platform/util/text-matching/src/com/intellij/util/text/matching/MatchedFragment.kt
// - platform/util/text-matching/src/com/intellij/util/text/matching/CharArrayUtil.kt
// - platform/util/text-matching/src/com/intellij/util/text/matching/AsciiUtils.kt (isAscii)
// - platform/util/text-matching/src/com/intellij/util/text/matching/KeyboardLayoutConverter.kt
// - platform/util/text-matching/src/com/intellij/util/text/matching/KeyboardLayoutUtil.java
// - platform/util/base/src/com/intellij/util/text/NameUtilCore.kt (nextWord, isWordStart, nameToWordList)
// - platform/util/base/src/com/intellij/util/text/CodePoint.kt
// - platform/util/text-matching/test/com/intellij/platform/util/text/matching/NameUtilMatchingTest.kt

//! IntelliJ's fuzzy name matcher (`MinusculeMatcher`), which navigation, completion, speed search
//! and the Git branches popup use. A pattern matches a name when its characters appear in the name
//! in order, each run of them at a word start: a camel hump, a digit, or a letter after a
//! separator such as `_`, `-`, `.` or a space.
//!
//! `MinusculeMatcherImpl` reads the pattern so:
//! - `*` matches any text, so after it the next letters may also match in the middle of a word;
//! - a space also matches any text, but the next letters must start a word;
//! - a trailing space means the match must end the name or have a space after it in the name,
//!   unless the pattern's last letter is uppercase or a digit;
//! - an uppercase letter matches only an uppercase letter or a word start when the pattern mixes
//!   cases (it has a lowercase letter, and an uppercase one that isn't its first character) or the
//!   mode is [`MatchingMode::MatchCase`];
//! - a pattern of only non-Latin letters, typed with a Russian keyboard layout, also matches as
//!   the Latin keys it was typed with (`FixingLayoutMatcher`).
//!
//! [`build_matcher`] (`NameUtil.buildMatcher`) makes a matcher, and [`MatcherBuilder`] sets more
//! options. A [`MinusculeMatcher`] tells whether a name matches, which fragments of the name the
//! pattern matched (to highlight them), and the matching degree (to sort names, the highest
//! first).
//!
//! # Indexes
//!
//! IntelliJ works on UTF-16 units, as Java strings do. This port also matches on UTF-16 units, so
//! that it decides as IntelliJ does for all text. But the fragments it returns, and the fragments
//! it takes, are char indexes: the Unicode scalar values that `str::chars` counts. A character
//! outside the Basic Multilingual Plane (an emoji, for example) is one index here and two units in
//! IntelliJ. As in IntelliJ, the matcher sees the two surrogate units of such a character, which
//! are no letter, digit or cased character. If a fragment boundary falls between them (possible
//! only when the pattern has such characters too), the fragment widens to the whole character.
//! [`byte_ranges`] turns fragments into byte ranges, to slice or highlight the name.
//!
//! # Not ported
//!
//! - `TypoTolerantMatcher` and `FixingLayoutTypoTolerantMatcher` (`MatcherBuilder.typoTolerant`).
//! - `PinyinMatcher`. `MatcherBuilder.build` adds it as a fallback for patterns of lowercase Latin
//!   letters, to match Chinese names by the pinyin initials of their ideographs. It needs a table
//!   of the pinyin of each ideograph, and it changes a result only for names with CJK ideographs.
//! - The table of `KeyboardLayoutUtil` that IntelliJ fills from the keys the user types. Jolt
//!   always uses the built-in Russian layout (see [`MatcherBuilder::build`]).
//! - The deprecated `NameUtil.MatchingCaseSensitivity`. Its `NONE`, `FIRST_LETTER` and `ALL` are
//!   [`MatchingMode::IgnoreCase`], [`MatchingMode::FirstLetter`] and [`MatchingMode::MatchCase`].
//! - `NameUtilCore.splitNameIntoWordList` and the other `NameUtil` helpers, which the matcher
//!   doesn't use.
//!
//! # Character classes
//!
//! The matcher classifies characters with Java's `Character` methods. This port does so:
//! - `isUpperCase` and `isLowerCase`: `char::is_uppercase` and `char::is_lowercase`, which have
//!   the same definition (the letter categories plus `Other_Uppercase` or `Other_Lowercase`).
//! - `toUpperCase(char)` and `toLowerCase(char)`, the simple case mapping: `char::to_uppercase`
//!   and `char::to_lowercase` when they give one character, plus the few characters whose full
//!   mapping has several characters where the simple mapping has one.
//! - Kotlin's `Char.isWhitespace`: `char::is_whitespace`, less U+0085 and plus U+001C to U+001F.
//! - `isDigit` (the category `Nd`), `isIdeographic` and the scripts that `isKanaBreak` compares:
//!   tables from the Unicode Character Database.
//! - `isLetter` (the categories `L*`): `char::is_alphabetic` less the numeric characters. This
//!   also takes the marks of the `Other_Alphabetic` property, such as Indic vowel signs, for
//!   letters, where Java doesn't. The standard library has no general category, and a table of
//!   all letters is large.
//!
//! The standard library and the tables follow newer Unicode versions than the Java runtime of
//! IntelliJ, so characters assigned since can have other classes than in IntelliJ.

// Fragments are lists of ranges, which this lint takes for a range meant to be collected.
#![allow(clippy::single_range_in_vec_init)]

use std::ops::Range;

/// `MatchingMode`: how the case of the pattern's letters must match the name's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchingMode {
    /// `IGNORE_CASE`: letters match in either case ("foo" matches "FOO", "WL" matches
    /// "weblogic").
    IgnoreCase,
    /// `FIRST_LETTER`: the pattern's first letter, after leading wildcards, must have the case of
    /// the name's first character ("Foo" matches "Foobar" but not "fooBar"). The other letters
    /// match in either case.
    FirstLetter,
    /// `MATCH_CASE`: all letters must match in case ("WL" matches "WebLogic", not "Weblogic").
    MatchCase,
}

/// `NameUtil.buildMatcher(pattern, matchingMode)`: the matcher for `pattern`, with no hard
/// separators. The Git branches popup filters with `build_matcher(&format!("*{pattern}"),
/// MatchingMode::IgnoreCase)`, its pattern trimmed (`GitBranchesPopupStepBase.setSearchPattern`).
pub fn build_matcher(pattern: &str, matching_mode: MatchingMode) -> MinusculeMatcher {
    MatcherBuilder::new(pattern).with_matching_mode(matching_mode).build()
}

/// `NameUtil.MatcherBuilder`: the options of a matcher, then [`MatcherBuilder::build`].
#[derive(Clone, Debug)]
pub struct MatcherBuilder {
    pattern: String,
    separators: String,
    matching_mode: MatchingMode,
    prefer_start: bool,
    all_occurrences: bool,
}

impl MatcherBuilder {
    /// `NameUtil.buildMatcher(pattern)`: a matcher that ignores case and has no hard separators.
    pub fn new(pattern: &str) -> Self {
        Self {
            pattern: pattern.to_owned(),
            separators: String::new(),
            matching_mode: MatchingMode::IgnoreCase,
            prefer_start: false,
            all_occurrences: false,
        }
    }

    /// `withMatchingMode`.
    pub fn with_matching_mode(mut self, matching_mode: MatchingMode) -> Self {
        self.matching_mode = matching_mode;
        self
    }

    /// `withSeparators`: the hard separators. A lowercase pattern letter doesn't match across them
    /// to a later word; an uppercase letter or the same separator in the pattern does. A match
    /// after one of them also has a lower degree.
    pub fn with_separators(mut self, separators: &str) -> Self {
        self.separators = separators.to_owned();
        self
    }

    /// `preferringStartMatches`: a match from the name's start has a much higher degree.
    pub fn preferring_start_matches(mut self) -> Self {
        self.prefer_start = true;
        self
    }

    /// `allOccurrences`: the fragments are those of every match in the name, not only the first
    /// (`AllOccurrencesMatcher`).
    pub fn all_occurrences(mut self) -> Self {
        self.all_occurrences = true;
        self
    }

    /// `build`: a `FixingLayoutMatcher`. It matches with the pattern, and when that finds nothing,
    /// with the pattern converted from the Russian keyboard layout to the Latin one, if the
    /// pattern's letters are all non-Latin. IntelliJ converts with `KeyboardLayoutUtil`: with the
    /// layout it learned from the keys the user typed, or else (always on Linux) the built-in
    /// Russian layout. Jolt doesn't learn layouts, so it always uses the built-in one.
    ///
    /// IntelliJ also wraps the matcher in a `PinyinMatcher`, which isn't ported.
    pub fn build(&self) -> MinusculeMatcher {
        let matcher = MinusculeMatcher::fixing_layout(&self.pattern, self.matching_mode, &self.separators);
        MinusculeMatcher { prefer_start: self.prefer_start, all_occurrences: self.all_occurrences, ..matcher }
    }
}

/// `MinusculeMatcher`: tells whether names match a pattern, where, and how well.
///
/// The fragments are char indexes into the name (see the module documentation), sorted.
#[derive(Clone, Debug)]
pub struct MinusculeMatcher {
    main: MinusculeMatcherImpl,
    /// The `MatcherWithFallback` part of a `FixingLayoutMatcher`: the matcher for the pattern
    /// converted from the Russian layout, when it differs.
    fallback: Option<MinusculeMatcherImpl>,
    /// Whether `PreferStartMatchMatcherWrapper` is around it.
    prefer_start: bool,
    /// Whether it is an `AllOccurrencesMatcher`.
    all_occurrences: bool,
    /// A text to find as it is but for its case, in place of the pattern.
    substring: Option<Vec<char>>,
}

/// `PreferStartMatchMatcherWrapper.START_MATCH_WEIGHT`.
const START_MATCH_WEIGHT: i32 = 10000;

impl MinusculeMatcher {
    /// `MinusculeMatcherImpl(pattern, matchingMode, hardSeparators)`: the matcher alone, without
    /// the keyboard layout fallback that [`build_matcher`] adds.
    pub fn new(pattern: &str, matching_mode: MatchingMode, hard_separators: &str) -> Self {
        let main = MinusculeMatcherImpl::new(pattern, matching_mode, hard_separators);
        Self { main, fallback: None, prefer_start: false, all_occurrences: false, substring: None }
    }

    /// Finds `text` anywhere, ignoring case (`StringUtil.indexOfIgnoreCase`).
    pub fn substring(text: &str) -> Self {
        Self { substring: Some(text.chars().collect()), ..Self::new(text, MatchingMode::IgnoreCase, "") }
    }

    fn find_substring(&self, name: &str) -> Option<Option<Range<usize>>> {
        let sought = self.substring.as_ref()?;
        let name: Vec<char> = name.chars().collect();
        let same = |(one, other): (&char, &char)| one == other || one.to_lowercase().eq(other.to_lowercase());
        let at = (0..=name.len().checked_sub(sought.len())?).find(|at| name[*at..].iter().zip(sought).all(same));
        Some(at.map(|at| at..at + sought.len()))
    }

    /// `FixingLayoutMatcher(pattern, matchingMode, hardSeparators, PlatformKeyboardLayoutConverter)`.
    fn fixing_layout(pattern: &str, matching_mode: MatchingMode, hard_separators: &str) -> Self {
        // `withFixedLayout`
        let fallback = fix_layout(pattern)
            .filter(|fixed| fixed != pattern)
            .map(|fixed| MinusculeMatcherImpl::new(&fixed, matching_mode, hard_separators));
        let main = MinusculeMatcherImpl::new(pattern, matching_mode, hard_separators);
        Self { main, fallback, prefer_start: false, all_occurrences: false, substring: None }
    }

    /// `pattern`: the pattern, less a trailing `"* "`.
    pub fn pattern(&self) -> String {
        String::from_utf16_lossy(&self.main.pattern)
    }

    /// `matches`: whether `name` matches the pattern.
    pub fn matches(&self, name: &str) -> bool {
        if self.substring.is_some() {
            return self.matching_fragments(name).is_some();
        }
        let name = utf16(name);
        self.main.match_name(&name).is_some() || self.fallback.as_ref().is_some_and(|f| f.match_name(&name).is_some())
    }

    /// `match` (`matchingFragments` before): the fragments of `name` the pattern matched, as
    /// sorted char-index ranges, or `None` when it doesn't match. An empty pattern matches with
    /// no fragment.
    pub fn matching_fragments(&self, name: &str) -> Option<Vec<Range<usize>>> {
        if self.substring.is_some() {
            return self.find_substring(name).flatten().map(|found| vec![found]);
        }
        let units = utf16(name);
        self.match_units(&units).map(|fragments| to_char_ranges(&units, fragments))
    }

    /// `AllOccurrencesMatcher.match`: the matches after one another, or only the first.
    fn match_units(&self, name: &[u16]) -> Option<Vec<Range<usize>>> {
        let mut all = self.match_once(name)?;
        while self.all_occurrences
            && let Some(offset) = all.last().map(|last| last.end)
            && let Some(more) = self.match_once(&name[offset..]).filter(|more| !more.is_empty())
        {
            all.extend(more.into_iter().map(|range| range.start + offset..range.end + offset));
        }
        Some(all)
    }

    /// `MatcherWithFallback.match`: the fallback's fragments when the pattern's own are none.
    fn match_once(&self, name: &[u16]) -> Option<Vec<Range<usize>>> {
        let main = self.main.match_name(name);
        match &self.fallback {
            Some(fallback) if main.as_ref().is_none_or(Vec::is_empty) => fallback.match_name(name),
            _ => main,
        }
    }

    /// `matchingDegree(name)`: how well `name` matches, higher being better; `i32::MIN` when it
    /// doesn't match.
    pub fn matching_degree(&self, name: &str) -> i32 {
        if self.substring.is_some() {
            return i32::from(self.matches(name));
        }
        self.matching_degree_with_start_case(name, false)
    }

    /// `matchingDegree(name, valueStartCaseMatch)`: [`MinusculeMatcher::matching_degree`], where
    /// with `value_start_case_match` the case of the name's first letter matching the pattern's
    /// counts much more (completion uses it, as the case tells classes from other names in Java).
    pub fn matching_degree_with_start_case(&self, name: &str, value_start_case_match: bool) -> i32 {
        let units = utf16(name);
        let main = self.main.match_name(&units);
        let (matcher, fragments) = match &self.fallback {
            Some(fallback) if main.as_ref().is_none_or(Vec::is_empty) => (fallback, fallback.match_name(&units)),
            _ => (&self.main, main),
        };
        matcher.matching_degree(&units, value_start_case_match, fragments.as_deref()) + self.start_bonus(fragments.as_deref())
    }

    fn start_bonus(&self, fragments: Option<&[Range<usize>]>) -> i32 {
        let starts = fragments.and_then(<[_]>::first).is_some_and(|first| first.start == 0);
        if self.prefer_start && starts { START_MATCH_WEIGHT } else { 0 }
    }

    /// `matchingDegree(name, valueStartCaseMatch, fragments)`: the degree of `fragments`, which
    /// [`MinusculeMatcher::matching_fragments`] returned for `name` (the Git branches popup
    /// computes both, `GitBranchesTreeModelUtil`). `None` gives `i32::MIN`.
    pub fn matching_degree_with_fragments(&self, name: &str, value_start_case_match: bool, fragments: Option<&[Range<usize>]>) -> i32 {
        let units = utf16(name);
        let fragments = fragments.map(|fragments| to_unit_ranges(name, fragments));
        // `MatcherWithFallback.matchingDegree`: the degree as the matcher that gave the fragments
        // has it.
        let matcher = match &self.fallback {
            Some(fallback) if self.main.match_name(&units).is_none_or(|f| f.is_empty()) => fallback,
            _ => &self.main,
        };
        matcher.matching_degree(&units, value_start_case_match, fragments.as_deref()) + self.start_bonus(fragments.as_deref())
    }

    /// `isStartMatch(name)`: whether `name` matches from its first character.
    pub fn is_start_match(&self, name: &str) -> bool {
        self.matching_fragments(name).is_some_and(|fragments| is_start_match(&fragments))
    }
}

/// `MinusculeMatcher.isStartMatch(sortedFragments)`: whether the first fragment starts the name
/// (or there is none).
pub fn is_start_match(fragments: &[Range<usize>]) -> bool {
    fragments.first().is_none_or(|first| first.start == 0)
}

/// The byte ranges in `name` of char-index `fragments` (as [`MinusculeMatcher::matching_fragments`]
/// returns them), to slice the name or highlight the fragments.
pub fn byte_ranges(name: &str, fragments: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut offsets: Vec<usize> = name.char_indices().map(|(offset, _)| offset).collect();
    offsets.push(name.len());
    fragments.iter().map(|fragment| offsets[fragment.start]..offsets[fragment.end]).collect()
}

/// `NameUtilCore.splitNameIntoWordList`: `name` split at underscores, then into its words
/// (camel humps, digit runs, other characters one by one).
pub fn split_name_into_word_list(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in name.split('_') {
        let text = utf16(part);
        let mut start = 0;
        while start < text.len() {
            let next = next_word(&text, start);
            words.push(String::from_utf16_lossy(&text[start..next]));
            start = next;
        }
    }
    words
}

/// `NameUtilCore.nameToWordList`: `name` split into runs of digits, of capitals (the last of
/// several starting the next word when lowercase follows), of capitals then lowercase, and of other
/// characters; blank runs are dropped.
pub fn name_to_word_list(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let word_start = index;
        let (mut upper, mut lower, mut digits, mut special) = (0, 0, 0, 0);
        while index < chars.len() {
            let c = chars[index];
            if c.is_numeric() {
                if upper > 0 || lower > 0 || special > 0 {
                    break;
                }
                digits += 1;
            } else if c.is_uppercase() {
                if lower > 0 || digits > 0 || special > 0 {
                    break;
                }
                upper += 1;
            } else if c.is_lowercase() {
                if digits > 0 || special > 0 {
                    break;
                }
                if upper > 1 {
                    index -= 1;
                    break;
                }
                lower += 1;
            } else {
                if upper > 0 || lower > 0 || digits > 0 {
                    break;
                }
                special += 1;
            }
            index += 1;
        }
        let word: String = chars[word_start..index].iter().collect();
        if !word.trim().is_empty() {
            words.push(word);
        }
    }
    words
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// UTF-16 fragments of `name` as char indexes. A boundary between the two units of a surrogate
/// pair widens the fragment to the whole character.
fn to_char_ranges(name: &[u16], fragments: Vec<Range<usize>>) -> Vec<Range<usize>> {
    if !name.iter().any(|&unit| is_low_surrogate(unit)) {
        return fragments;
    }
    // The characters that start before each offset.
    let mut chars_before = Vec::with_capacity(name.len() + 1);
    let mut chars = 0;
    for &unit in name {
        chars_before.push(chars);
        if !is_low_surrogate(unit) {
            chars += 1;
        }
    }
    chars_before.push(chars);
    let inside_pair = |offset: usize| name.get(offset).is_some_and(|&unit| is_low_surrogate(unit));
    fragments
        .into_iter()
        .map(|fragment| chars_before[fragment.start] - usize::from(inside_pair(fragment.start))..chars_before[fragment.end])
        .collect()
}

/// Char-index fragments of `name` as UTF-16 offsets.
fn to_unit_ranges(name: &str, fragments: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut offsets = Vec::with_capacity(name.len() + 1);
    let mut offset = 0;
    for c in name.chars() {
        offsets.push(offset);
        offset += c.len_utf16();
    }
    offsets.push(offset);
    fragments.iter().map(|fragment| offsets[fragment.start]..offsets[fragment.end]).collect()
}

/// `MinusculeMatcherImpl.MAX_CAMEL_HUMP_MATCHING_LENGTH`: camel-hump matching takes more than
/// linear time, so a longer pattern matches as a plain prefix (or substring after `*`).
const MAX_CAMEL_HUMP_MATCHING_LENGTH: usize = 100;

const SPACE: u16 = b' ' as u16;
const ASTERISK: u16 = b'*' as u16;
const DOT: u16 = b'.' as u16;

/// `MinusculeMatcherImpl`: the matching itself, on UTF-16 units. Fragments are UTF-16 ranges.
#[derive(Clone, Debug)]
struct MinusculeMatcherImpl {
    pattern: Vec<u16>,
    is_lower_case: Vec<bool>,
    is_upper_case: Vec<bool>,
    is_word_separator: Vec<bool>,
    to_upper_case: Vec<u16>,
    to_lower_case: Vec<u16>,
    hard_separators: Vec<u16>,
    matching_mode: MatchingMode,
    mixed_case: bool,
    has_separators: bool,
    has_dots: bool,
    /// The lower and upper case of each pattern character that isn't a wildcard, in pairs.
    meaningful_characters: Vec<u16>,
}

impl MinusculeMatcherImpl {
    fn new(pattern: &str, matching_mode: MatchingMode, hard_separators: &str) -> Self {
        let pattern = utf16(pattern.strip_suffix("* ").unwrap_or(pattern));
        let is_word_separator: Vec<bool> = pattern.iter().map(|&c| is_word_separator(c)).collect();
        let is_upper_case: Vec<bool> = pattern.iter().map(|&c| is_upper_case(c.into())).collect();
        let is_lower_case: Vec<bool> = pattern.iter().map(|&c| is_lower_case(c.into())).collect();
        let to_upper_case: Vec<u16> = pattern.iter().map(|&c| to_upper_case(c)).collect();
        let to_lower_case: Vec<u16> = pattern.iter().map(|&c| to_lower_case(c)).collect();

        let mut meaningful_characters = Vec::new();
        let mut seen_non_wildcard = false;
        let mut seen_lower_case = false;
        let mut seen_upper_case_not_immediately_after_wildcard = false;
        let mut has_dots = false;
        let mut has_separators = false;
        for (k, &c) in pattern.iter().enumerate() {
            if is_lower_case[k] {
                seen_lower_case = true;
            }
            if c == DOT {
                has_dots = true;
            }
            if seen_non_wildcard && is_upper_case[k] {
                seen_upper_case_not_immediately_after_wildcard = true;
            }
            if !is_wildcard(c) {
                seen_non_wildcard = true;
                meaningful_characters.push(to_lower_case[k]);
                meaningful_characters.push(to_upper_case[k]);
            }
            if seen_non_wildcard && is_word_separator[k] {
                has_separators = true;
            }
        }

        Self {
            pattern,
            is_lower_case,
            is_upper_case,
            is_word_separator,
            to_upper_case,
            to_lower_case,
            hard_separators: utf16(hard_separators),
            matching_mode,
            mixed_case: seen_lower_case && seen_upper_case_not_immediately_after_wildcard,
            has_separators,
            has_dots,
            meaningful_characters,
        }
    }

    /// `match`: the sorted fragments the pattern matched in `name`, or `None`.
    fn match_name(&self, name: &[u16]) -> Option<Vec<Range<usize>>> {
        if name.len() < self.meaningful_characters.len() / 2 {
            return None;
        }
        if self.pattern.len() > MAX_CAMEL_HUMP_MATCHING_LENGTH {
            return self.match_by_substring(name);
        }
        if !name_contains_all_meaningful_chars_in_order(name, &self.meaningful_characters) {
            return None;
        }
        // The fragments come last first.
        let mut fragments = self.match_wildcards(name, 0, Some(0))?;
        fragments.reverse();
        Some(fragments)
    }

    /// `matchBySubstring`: the pattern's characters, wildcards left out, as a prefix of `name`, or
    /// anywhere in it when the pattern starts with `*`. Wildcards in the name are skipped.
    fn match_by_substring(&self, name: &[u16]) -> Option<Vec<Range<usize>>> {
        let meaningful_characters_count = self.meaningful_characters.len() / 2;
        if name.len() < meaningful_characters_count {
            return None;
        }
        if self.is_pattern_char(0, ASTERISK) {
            return (0..=name.len() - meaningful_characters_count).find_map(|i| {
                let length = self.meaningful_chars_match_at(name, i);
                (length != 0).then(|| vec![i..i + length])
            });
        }
        let length = self.meaningful_chars_match_at(name, 0);
        (length != 0).then(|| vec![0..length])
    }

    /// `meaningfulCharsMatchAt`: the length the pattern's characters match at `name_index`, 0 if
    /// they don't.
    fn meaningful_chars_match_at(&self, name: &[u16], name_index: usize) -> usize {
        let meaningful = &self.meaningful_characters;
        let mut meaningful_char_index = 0;
        let mut name_pos = name_index;
        while name_pos < name.len() && meaningful_char_index + 1 < meaningful.len() {
            let c = name[name_pos];
            if c == meaningful[meaningful_char_index] || c == meaningful[meaningful_char_index + 1] {
                meaningful_char_index += 2;
                name_pos += 1;
            } else if is_wildcard(c) {
                name_pos += 1;
            } else {
                return 0;
            }
        }
        name_pos - name_index
    }

    /// `matchWildcards`: after a wildcard (`*` or a space), finds the first non-wildcard pattern
    /// character in `name` from `name_index`, and matches a fragment there. `None` for
    /// `name_index` is IntelliJ's -1, no match.
    fn match_wildcards(&self, name: &[u16], pattern_index: usize, name_index: Option<usize>) -> Option<Vec<Range<usize>>> {
        let name_index = name_index?;
        if !self.is_wildcard_at(pattern_index) {
            return if pattern_index == self.pattern.len() {
                Some(Vec::new())
            } else {
                self.match_fragment(name, pattern_index, name_index)
            };
        }

        let mut pattern_index = pattern_index + 1;
        while self.is_wildcard_at(pattern_index) {
            pattern_index += 1;
        }

        if pattern_index == self.pattern.len() {
            // The trailing space should match if the pattern ends with the last word part, or
            // only its first hump character.
            if self.is_trailing_space_pattern()
                && name_index != name.len()
                && (pattern_index < 2 || !self.is_upper_case_or_digit(pattern_index - 2))
            {
                let space_index = index_of(name, SPACE, name_index, name.len(), false)?;
                return Some(vec![space_index..space_index + 1]);
            }
            return Some(Vec::new());
        }

        let next = self.find_next_pattern_char_occurrence(name, name_index, pattern_index);
        self.match_skipping_words(name, pattern_index, next, true)
    }

    /// `isTrailingSpacePattern`.
    fn is_trailing_space_pattern(&self) -> bool {
        self.pattern.last() == Some(&SPACE)
    }

    /// `isUpperCaseOrDigit`.
    fn is_upper_case_or_digit(&self, pattern_index: usize) -> bool {
        self.is_upper_case[pattern_index] || is_digit(self.pattern[pattern_index].into())
    }

    /// `matchSkippingWords`: tries each place in `name`, from `name_index`, that the pattern
    /// character at `pattern_index` could match, with `matchInsideFragment` there.
    fn match_skipping_words(
        &self,
        name: &[u16],
        pattern_index: usize,
        name_index: Option<usize>,
        allow_special_chars: bool,
    ) -> Option<Vec<Range<usize>>> {
        let mut name_index = name_index;
        let mut max_found_length = 0;
        while let Some(index) = name_index {
            let fragment_length = if self.seems_like_fragment_start(name, pattern_index, index) {
                self.max_matching_fragment(name, pattern_index, index)
            } else {
                0
            };

            // Match the remaining pattern only if no fragment as long or longer was seen. After
            // one, matching the remaining pattern letters with the remaining name failed, and
            // with less of the name left it fails again.
            if fragment_length > max_found_length || index + fragment_length == name.len() && self.is_trailing_space_pattern() {
                if !self.is_middle_match(name, pattern_index, index) {
                    max_found_length = fragment_length;
                }
                if let Some(ranges) = self.match_inside_fragment(name, pattern_index, index, fragment_length) {
                    return Some(ranges);
                }
            }
            let next = self.find_next_pattern_char_occurrence(name, index + 1, pattern_index);
            name_index = if allow_special_chars { next } else { self.check_for_special_chars(name, index + 1, next, pattern_index) };
        }
        None
    }

    /// `findNextPatternCharOccurrence`: the next word start that the pattern character can match,
    /// or any place after `*` or for a separator.
    fn find_next_pattern_char_occurrence(&self, name: &[u16], start_at: usize, pattern_index: usize) -> Option<usize> {
        if !self.is_pattern_char_before(pattern_index, ASTERISK) && !self.is_word_separator[pattern_index] {
            self.index_of_word_start(name, pattern_index, start_at)
        } else {
            self.index_of_ignore_case(name, start_at, pattern_index)
        }
    }

    /// `checkForSpecialChars`: `end`, unless matching there skips a hard separator or a dot that
    /// the pattern doesn't allow skipping.
    fn check_for_special_chars(&self, name: &[u16], start: usize, end: Option<usize>, pattern_index: usize) -> Option<usize> {
        let end = end?;
        // Pattern humps may match in words separated by the hard separators, lowercase letters
        // may not.
        if !self.has_separators && !self.mixed_case && index_of_any(name, &self.hard_separators, start, end).is_some() {
            return None;
        }
        // If the user has typed a dot, don't skip other dots between humps, but one pattern dot
        // may match several name dots.
        if self.has_dots && !self.is_pattern_char_before(pattern_index, DOT) && index_of(name, DOT, start, end, false).is_some() {
            return None;
        }
        Some(end)
    }

    /// `seemsLikeFragmentStart`.
    fn seems_like_fragment_start(&self, name: &[u16], pattern_index: usize, next_occurrence: usize) -> bool {
        // Uppercase should match either uppercase or a word start.
        !self.is_upper_case[pattern_index]
            || is_upper_case(name[next_occurrence].into())
            || is_word_start(name, next_occurrence)
            // Accept uppercase matching lowercase if the whole prefix is uppercase and case
            // sensitivity allows that.
            || !self.mixed_case && self.matching_mode != MatchingMode::MatchCase
    }

    /// `charEquals`.
    fn char_equals(&self, pattern_char: u16, pattern_index: usize, c: u16, ignore_case: bool) -> bool {
        pattern_char == c || ignore_case && (self.to_lower_case[pattern_index] == c || self.to_upper_case[pattern_index] == c)
    }

    /// `matchFragment`.
    fn match_fragment(&self, name: &[u16], pattern_index: usize, name_index: usize) -> Option<Vec<Range<usize>>> {
        let fragment_length = self.max_matching_fragment(name, pattern_index, name_index);
        if fragment_length == 0 {
            return None;
        }
        self.match_inside_fragment(name, pattern_index, name_index, fragment_length)
    }

    /// `maxMatchingFragment`: how many pattern characters from `pattern_index` match `name` from
    /// `name_index`.
    fn max_matching_fragment(&self, name: &[u16], pattern_index: usize, name_index: usize) -> usize {
        if !self.is_first_char_matching(name, name_index, pattern_index) {
            return 0;
        }

        let mut i = 1;
        let ignore_case = self.matching_mode != MatchingMode::MatchCase;
        while name_index + i < name.len() && pattern_index + i < self.pattern.len() {
            let name_char = name[name_index + i];
            if !self.char_equals(self.pattern[pattern_index + i], pattern_index + i, name_char, ignore_case) {
                if self.is_skipping_digit_between_pattern_digits(pattern_index + i, name_char) {
                    return 0;
                }
                break;
            }
            i += 1;
        }
        i
    }

    /// `isSkippingDigitBetweenPatternDigits`.
    fn is_skipping_digit_between_pattern_digits(&self, pattern_index: usize, name_char: u16) -> bool {
        is_digit(self.pattern[pattern_index].into()) && is_digit(self.pattern[pattern_index - 1].into()) && is_digit(name_char.into())
    }

    /// `matchInsideFragment`: given the longest fragment the pattern matches at `name_index`,
    /// matches the rest of the pattern, after it or after a shorter part of it.
    fn match_inside_fragment(
        &self,
        name: &[u16],
        pattern_index: usize,
        name_index: usize,
        fragment_length: usize,
    ) -> Option<Vec<Range<usize>>> {
        // Exact middle matches have to be at least of length 3, to prevent too many irrelevant
        // matches.
        let min_fragment = if self.is_middle_match(name, pattern_index, name_index) { 3 } else { 1 };
        self.improve_camel_humps(name, pattern_index, name_index, fragment_length, min_fragment)
            .or_else(|| self.find_longest_matching_prefix(name, pattern_index, name_index, fragment_length, min_fragment))
    }

    /// `isMiddleMatch`: whether the pattern character after `*` matches inside a word.
    fn is_middle_match(&self, name: &[u16], pattern_index: usize, name_index: usize) -> bool {
        self.is_pattern_char_before(pattern_index, ASTERISK)
            && !self.is_wildcard_at(pattern_index + 1)
            && is_letter_or_digit(name[name_index].into())
            && !is_word_start(name, name_index)
    }

    /// `findLongestMatchingPrefix`: matches the rest of the pattern with the rest of the name,
    /// after the longest matching fragment, then after shorter ones.
    fn find_longest_matching_prefix(
        &self,
        name: &[u16],
        pattern_index: usize,
        name_index: usize,
        fragment_length: usize,
        min_fragment: usize,
    ) -> Option<Vec<Range<usize>>> {
        if pattern_index + fragment_length >= self.pattern.len() {
            return Some(vec![name_index..name_index + fragment_length]);
        }

        // Try to match the remainder of the pattern with the remainder of the name. It may not
        // succeed with the longest matching fragment, then try shorter matches.
        let mut i = fragment_length;
        while i >= min_fragment || (i > 0 && self.is_wildcard_at(pattern_index + i)) {
            let ranges = if self.is_wildcard_at(pattern_index + i) {
                self.match_wildcards(name, pattern_index + i, Some(name_index + i))
            } else {
                let next_occurrence = self.find_next_pattern_char_occurrence(name, name_index + i + 1, pattern_index + i);
                let next_occurrence = self.check_for_special_chars(name, name_index + i, next_occurrence, pattern_index + i);
                next_occurrence.and_then(|next| self.match_skipping_words(name, pattern_index + i, Some(next), false))
            };
            if let Some(ranges) = ranges {
                return Some(append_range(ranges, name_index, i));
            }
            i -= 1;
        }
        None
    }

    /// `improveCamelHumps`: when the pattern is "CU" and the name is "CurrentUser", the prefix "Cu"
    /// already matches, but an uppercase "U" further on matches better.
    fn improve_camel_humps(
        &self,
        name: &[u16],
        pattern_index: usize,
        name_index: usize,
        max_fragment: usize,
        min_fragment: usize,
    ) -> Option<Vec<Range<usize>>> {
        for i in min_fragment..max_fragment {
            if self.is_uppercase_pattern_vs_lowercase_name_char(name, pattern_index + i, name_index + i)
                && let Some(ranges) = self.find_uppercase_match_further(name, pattern_index + i, name_index + i)
            {
                return Some(append_range(ranges, name_index, i));
            }
        }
        None
    }

    /// `isUppercasePatternVsLowercaseNameChar`.
    fn is_uppercase_pattern_vs_lowercase_name_char(&self, name: &[u16], pattern_index: usize, name_index: usize) -> bool {
        self.is_upper_case[pattern_index] && self.pattern[pattern_index] != name[name_index]
    }

    /// `findUppercaseMatchFurther`.
    fn find_uppercase_match_further(&self, name: &[u16], pattern_index: usize, name_index: usize) -> Option<Vec<Range<usize>>> {
        let next_word_start = self.index_of_word_start(name, pattern_index, name_index);
        self.match_wildcards(name, pattern_index, next_word_start)
    }

    /// `isFirstCharMatching`: whether the pattern character matches at `name_index`, with the
    /// case of the name's first character for the pattern's first letter in
    /// [`MatchingMode::FirstLetter`].
    fn is_first_char_matching(&self, name: &[u16], name_index: usize, pattern_index: usize) -> bool {
        if name_index >= name.len() {
            return false;
        }

        let ignore_case = self.matching_mode != MatchingMode::MatchCase;
        if !self.char_equals(self.pattern[pattern_index], pattern_index, name[name_index], ignore_case) {
            return false;
        }

        !(self.matching_mode == MatchingMode::FirstLetter
            && (pattern_index == 0 || pattern_index == 1 && self.is_wildcard_at(0))
            && self.has_case(pattern_index)
            && self.is_upper_case[pattern_index] != is_upper_case(name[0].into()))
    }

    /// `hasCase`.
    fn has_case(&self, pattern_index: usize) -> bool {
        self.is_upper_case[pattern_index] || self.is_lower_case[pattern_index]
    }

    /// `isWildcard(patternIndex)`: false past the pattern's end.
    fn is_wildcard_at(&self, pattern_index: usize) -> bool {
        self.pattern.get(pattern_index).is_some_and(|&c| is_wildcard(c))
    }

    /// `isPatternChar`: false past the pattern's end.
    fn is_pattern_char(&self, pattern_index: usize, c: u16) -> bool {
        self.pattern.get(pattern_index) == Some(&c)
    }

    /// `isPatternChar(patternIndex - 1, c)`: false before the pattern's start.
    fn is_pattern_char_before(&self, pattern_index: usize, c: u16) -> bool {
        pattern_index.checked_sub(1).is_some_and(|before| self.is_pattern_char(before, c))
    }

    /// `indexOfWordStart`: the first word start from `start_from` that the pattern character
    /// matches, or any place for a character other than a letter or digit.
    fn index_of_word_start(&self, name: &[u16], pattern_index: usize, start_from: usize) -> Option<usize> {
        let p = self.pattern[pattern_index];
        if start_from >= name.len()
            || self.mixed_case && self.is_lower_case[pattern_index] && !(pattern_index > 0 && self.is_word_separator[pattern_index - 1])
        {
            return None;
        }
        let mut i = start_from;
        let is_special_symbol = !is_letter_or_digit(p.into());
        loop {
            i = self.index_of_ignore_case(name, i, pattern_index)?;
            if is_special_symbol || is_word_start(name, i) {
                return Some(i);
            }
            i += 1;
        }
    }

    /// `indexOfIgnoreCase`: the next place the pattern character matches, in either case. An ASCII
    /// character (`AsciiUtils.isAscii`) matches only its own upper and lower case; others match
    /// as Kotlin's `Char.equals(ignoreCase = true)` does.
    fn index_of_ignore_case(&self, name: &[u16], from_index: usize, pattern_index: usize) -> Option<usize> {
        let p = self.pattern[pattern_index];
        if p < 0x80 {
            let (upper, lower) = (self.to_upper_case[pattern_index], self.to_lower_case[pattern_index]);
            return (from_index..name.len()).find(|&i| name[i] == upper || name[i] == lower);
        }
        index_of(name, p, from_index, name.len(), true)
    }

    /// `matchingDegree`, which is `MinusculeMatcher.calculateHumpedMatchingScore`: how well
    /// `fragments` match, from the case of the matched letters, the humps skipped, and whether
    /// the match starts a word, starts or ends the name, and follows a hard separator.
    fn matching_degree(&self, name: &[u16], value_start_case_match: bool, fragments: Option<&[Range<usize>]>) -> i32 {
        let Some(fragments) = fragments else { return i32::MIN };
        let (Some(first), Some(last)) = (fragments.first(), fragments.last()) else { return 0 };
        let pattern = &self.pattern;

        let start_match = first.start == 0;
        let valued_start_match = start_match && value_start_case_match;

        let mut matching_case = 0;
        let mut p: Option<usize> = None;

        let mut skipped_humps = 0;
        let mut next_hump_start = 0;
        let mut hump_start_matched_upper_case = false;
        for (fragment_index, range) in fragments.iter().enumerate() {
            for i in range.clone() {
                let after_gap = i == range.start && fragment_index != 0;
                let mut is_hump_start = false;
                while next_hump_start <= i {
                    if next_hump_start == i {
                        is_hump_start = true;
                    } else if after_gap {
                        skipped_humps += 1;
                    }
                    next_hump_start = if next_hump_start < name.len() && is_digit(name[next_hump_start].into()) {
                        next_hump_start + 1 // Treat each digit as a separate hump.
                    } else {
                        next_word(name, next_hump_start)
                    };
                }

                let c = name[i];
                p = index_of(pattern, c, p.map_or(0, |p| p + 1), pattern.len(), true);
                let Some(pattern_index) = p else { break };

                if is_hump_start {
                    hump_start_matched_upper_case = c == pattern[pattern_index] && self.is_upper_case[pattern_index];
                }

                // `evaluateCaseMatching`
                matching_case += if after_gap && is_hump_start && self.is_lower_case[pattern_index] {
                    // Disprefer when there's a hump but nothing in the pattern indicates the user
                    // meant it to be a hump.
                    -10
                } else if c == pattern[pattern_index] {
                    if self.is_upper_case[pattern_index] {
                        // Strongly prefer the user's uppercase matching uppercase: they made an
                        // effort to press Shift.
                        50
                    } else if i == 0 && valued_start_match {
                        // The very first letter case distinguishes classes in Java etc.
                        150
                    } else if is_hump_start {
                        // If lowercase matches lowercase hump start, that also means something.
                        1
                    } else {
                        0
                    }
                } else if is_hump_start {
                    // Disfavor hump starts where the pattern letter case doesn't match the name
                    // case.
                    -1
                } else if self.is_lower_case[pattern_index] && hump_start_matched_upper_case {
                    // Disfavor lowercase non-humps matching uppercase in the name.
                    -1
                } else {
                    0
                };
            }
        }

        let start_index = first.start;
        let after_separator = index_of_any(name, &self.hard_separators, 0, start_index).is_some();
        let word_start = start_index == 0 || is_word_start(name, start_index) && !is_word_start(name, start_index - 1);
        let final_match = last.end == name.len();

        (if word_start { 1000 } else { 0 }) + matching_case - fragments.len() as i32 - skipped_humps * 10
            + (if after_separator { 0 } else { 2 })
            + i32::from(start_match)
            + i32::from(final_match)
    }
}

/// `MinusculeMatcherImpl.isWildcard(Char)`.
fn is_wildcard(c: u16) -> bool {
    c == SPACE || c == ASTERISK
}

/// `MinusculeMatcherImpl.isWordSeparator`.
fn is_word_separator(c: u16) -> bool {
    is_whitespace(c.into()) || c < 0x80 && b"_-:+.".contains(&(c as u8))
}

/// `MinusculeMatcherImpl.appendRange`: `ranges` (the later fragments, last first) with the
/// fragment of `length` at `from` added, or joined to the next one when they touch.
fn append_range(mut ranges: Vec<Range<usize>>, from: usize, length: usize) -> Vec<Range<usize>> {
    match ranges.last_mut() {
        Some(last) if last.start == from + length => last.start = from,
        _ => ranges.push(from..from + length),
    }
    ranges
}

/// `MinusculeMatcher.nameContainsAllMeaningfulCharsInOrder`: a quick check that the pattern's
/// characters appear in `name` in order, in either case.
fn name_contains_all_meaningful_chars_in_order(name: &[u16], meaningful_chars: &[u16]) -> bool {
    let index_from = |c: u16, from: usize| name[from..].iter().position(|&n| n == c).map(|i| from + i);
    let mut meaningful_char_index = 0;
    let mut name_index = 0;
    while meaningful_char_index + 1 < meaningful_chars.len() {
        if name_index >= name.len() {
            return false;
        }
        let c1 = meaningful_chars[meaningful_char_index];
        let index_of1 = index_from(c1, name_index);
        if index_of1 == Some(name_index) {
            // For the character found on the very first index, skip the second search: there
            // cannot be a better result.
            name_index += 1;
        } else {
            let c2 = meaningful_chars[meaningful_char_index + 1];
            if c1 == c2 {
                // For digits and symbols, the lower case is the upper case: skip the second search.
                let Some(index_of1) = index_of1 else { return false };
                name_index = index_of1 + 1;
            } else {
                name_index = match (index_of1, index_from(c2, name_index)) {
                    (Some(index_of1), Some(index_of2)) => index_of1.min(index_of2) + 1,
                    (Some(index), None) | (None, Some(index)) => index + 1,
                    (None, None) => return false,
                };
            }
        }
        meaningful_char_index += 2;
    }
    true
}

/// `indexOf(s, c, start, end, ignoreCase)` (`CharArrayUtil.kt`): the first index of `c` in
/// `start..end`, clamped to `s`.
fn index_of(s: &[u16], c: u16, start: usize, end: usize, ignore_case: bool) -> Option<usize> {
    (start..end.min(s.len())).find(|&i| chars_equal(s[i], c, ignore_case))
}

/// `indexOfAny` (`CharArrayUtil.kt`): the first index of any of `chars` in `start..end`, clamped
/// to `s`.
fn index_of_any(s: &[u16], chars: &[u16], start: usize, end: usize) -> Option<usize> {
    if chars.is_empty() {
        return None;
    }
    (start..end.min(s.len())).find(|&i| chars.contains(&s[i]))
}

/// Kotlin's `Char.equals(other, ignoreCase)`: equal, or with `ignore_case` equal in upper case,
/// or in the lower case of their upper case (for Georgian).
fn chars_equal(a: u16, b: u16, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_case {
        return false;
    }
    let (upper_a, upper_b) = (to_upper_case(a), to_upper_case(b));
    upper_a == upper_b || to_lower_case(upper_a) == to_lower_case(upper_b)
}

// Keyboard layouts.

/// `FixingLayoutMatcher.fixLayout`: `pattern` typed with the Latin layout instead, if all its
/// letters are non-Latin; `None` otherwise.
fn fix_layout(pattern: &str) -> Option<String> {
    let pattern = utf16(pattern);
    let mut has_letters = false;
    let mut only_wrong_letters = true;
    for &c in &pattern {
        if is_letter(c.into()) {
            has_letters = true;
            if c <= 0x7F {
                only_wrong_letters = false;
                break;
            }
        }
    }
    if !(has_letters && only_wrong_letters) {
        return None;
    }
    let fixed: Vec<u16> = pattern.iter().map(|&c| ascii_for_char(c).unwrap_or(c)).collect();
    Some(String::from_utf16_lossy(&fixed))
}

/// `KeyboardLayoutUtil.getAsciiForChar` with no layout learned (`PlatformKeyboardLayoutConverter`):
/// the Latin key of a Russian character, in the character's case.
fn ascii_for_char(a: u16) -> Option<u16> {
    let lc = to_lower_case(a);
    let c = russian_to_english(lc)?;
    Some(if lc == a { c } else { to_upper_case(c) })
}

/// `RussianToEnglishKeyboardLayoutConverter.convert`: the key of the Latin (US) layout where the
/// Russian layout has `c`.
fn russian_to_english(c: u16) -> Option<u16> {
    #[rustfmt::skip]
    const LAYOUT: [(char, char); 33] = [
        ('й', 'q'), ('ц', 'w'), ('у', 'e'), ('к', 'r'), ('е', 't'), ('н', 'y'), ('г', 'u'), ('ш', 'i'),
        ('щ', 'o'), ('з', 'p'), ('х', '['), ('ъ', ']'), ('ф', 'a'), ('ы', 's'), ('в', 'd'), ('а', 'f'),
        ('п', 'g'), ('р', 'h'), ('о', 'j'), ('л', 'k'), ('д', 'l'), ('ж', ';'), ('э', '\''), ('я', 'z'),
        ('ч', 'x'), ('с', 'c'), ('м', 'v'), ('и', 'b'), ('т', 'n'), ('ь', 'm'), ('б', ','), ('ю', '.'),
        ('.', '/'),
    ];
    LAYOUT.iter().find(|&&(russian, _)| russian as u32 == u32::from(c)).map(|&(_, latin)| latin as u16)
}

// Words (`NameUtilCore`), on code points.

/// `NameUtilCore.nextWord`: the end of the word (hump) that starts at `start`. Digits form a
/// word, as do consecutive uppercase letters, and a character that is no letter or digit is a
/// word of its own.
fn next_word(text: &[u16], start: usize) -> usize {
    let ch = code_point_at(text, start);
    let ch_len = char_count(ch);
    if !is_letter_or_digit(ch) {
        return start + ch_len;
    }

    let mut i = start;
    while i < text.len() {
        let code_point = code_point_at(text, i);
        if !is_digit(code_point) {
            break;
        }
        i += char_count(code_point);
    }
    if i > start {
        // Digits form a separate hump.
        return i;
    }

    while i < text.len() {
        let code_point = code_point_at(text, i);
        if !is_upper_case(code_point) {
            break;
        }
        i += char_count(code_point);
    }

    if i > start + ch_len {
        // Several consecutive uppercase letters form a hump.
        if i == text.len() || !is_letter(code_point_at(text, i)) {
            return i;
        }
        return i - char_count(code_point_before(text, i));
    }

    if i == start {
        i += ch_len;
    }
    while i < text.len() {
        let code_point = code_point_at(text, i);
        if !is_letter(code_point) || is_word_start(text, i) {
            break;
        }
        i += char_count(code_point);
    }
    i
}

/// `NameUtilCore.isWordStart`: whether a word starts at `i`: an uppercase letter (not inside an
/// all-caps word), a digit, an ideograph, or a letter after a character that is no letter or digit
/// or after kana of another script.
fn is_word_start(text: &[u16], i: usize) -> bool {
    let cur = code_point_at(text, i);
    let prev = if i > 0 { Some(code_point_before(text, i)) } else { None };
    if is_upper_case(cur) {
        if prev.is_some_and(is_upper_case) {
            // Check that we're not in the middle of an all-caps word.
            let next_pos = i + char_count(cur);
            return next_pos < text.len() && is_lower_case(code_point_at(text, next_pos));
        }
        return true;
    }
    if is_digit(cur) {
        return true;
    }
    if !is_letter(cur) {
        return false;
    }
    if is_ideographic(cur) {
        // Consider every ideograph as a separate word.
        return true;
    }
    // IntelliJ checks the UTF-16 unit before `i` here, not the code point: after a character
    // outside the Basic Multilingual Plane, that is a surrogate, so a word starts.
    i == 0 || !is_letter_or_digit(text[i - 1].into()) || prev.is_some_and(|prev| is_kana_break(cur, prev))
}

const KANA_START: u32 = 0x3040;
const KANA_END: u32 = 0x3358;
const KANA2_START: u32 = 0xFF66;
const KANA2_END: u32 = 0xFF9D;

/// `NameUtilCore.maybeKana`.
fn maybe_kana(code_point: u32) -> bool {
    (KANA_START..=KANA_END).contains(&code_point) || (KANA2_START..=KANA2_END).contains(&code_point)
}

/// `NameUtilCore.isKanaBreak`: whether `prev` and `cur`, one of them kana, are of different
/// scripts, one Hiragana or Katakana and neither Common.
fn is_kana_break(cur: u32, prev: u32) -> bool {
    if !maybe_kana(cur) && !maybe_kana(prev) {
        return false;
    }
    let cur_script = unicode_script(cur);
    let prev_script = unicode_script(prev);
    if prev_script == cur_script {
        return false;
    }
    let is_kana = |script| script == UnicodeScript::Katakana || script == UnicodeScript::Hiragana;
    (is_kana(cur_script) || is_kana(prev_script)) && prev_script != UnicodeScript::Common && cur_script != UnicodeScript::Common
}

/// `CodePoint.kt`'s `UnicodeScript`: the scripts `isKanaBreak` tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnicodeScript {
    Common,
    Hiragana,
    Katakana,
    Unknown,
}

/// `CodePoint.unicodeScript`, for letters and digits: `isKanaBreak` sees no other characters, as
/// `isWordStart` returns before it for them.
fn unicode_script(code_point: u32) -> UnicodeScript {
    if in_ranges(HIRAGANA_LETTERS, code_point) {
        UnicodeScript::Hiragana
    } else if in_ranges(KATAKANA_LETTERS, code_point) {
        UnicodeScript::Katakana
    } else if in_ranges(COMMON_LETTERS_AND_DIGITS, code_point) {
        UnicodeScript::Common
    } else {
        UnicodeScript::Unknown
    }
}

// Code points (`CodePoint.kt`, `Character.codePointAt`).

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

fn to_code_point(high: u16, low: u16) -> u32 {
    0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00)
}

/// `Character.codePointAt`: the code point at `index`, of two units when they are a surrogate
/// pair.
fn code_point_at(text: &[u16], index: usize) -> u32 {
    let unit = text[index];
    match text.get(index + 1) {
        Some(&low) if is_high_surrogate(unit) && is_low_surrogate(low) => to_code_point(unit, low),
        _ => unit.into(),
    }
}

/// `Character.codePointBefore`: the code point that ends before `index`.
fn code_point_before(text: &[u16], index: usize) -> u32 {
    let unit = text[index - 1];
    match index.checked_sub(2).map(|high| text[high]) {
        Some(high) if is_low_surrogate(unit) && is_high_surrogate(high) => to_code_point(high, unit),
        _ => unit.into(),
    }
}

/// `CodePoint.charCount`: the UTF-16 units of a code point.
fn char_count(code_point: u32) -> usize {
    if code_point >= 0x10000 { 2 } else { 1 }
}

// Character classes (see the module documentation). They take code points, or UTF-16 units as
// Java's `char` methods do: a surrogate unit is no letter, digit, space or cased character.

fn as_char(code_point: u32) -> Option<char> {
    char::from_u32(code_point)
}

/// `Character.isUpperCase`.
fn is_upper_case(code_point: u32) -> bool {
    as_char(code_point).is_some_and(char::is_uppercase)
}

/// `Character.isLowerCase`.
fn is_lower_case(code_point: u32) -> bool {
    as_char(code_point).is_some_and(char::is_lowercase)
}

/// `Character.isLetter`, approximated: alphabetic and not numeric.
fn is_letter(code_point: u32) -> bool {
    as_char(code_point).is_some_and(|c| c.is_alphabetic() && !c.is_numeric())
}

/// `Character.isDigit`: the decimal digits (category `Nd`), which come in runs of ten from a zero.
fn is_digit(code_point: u32) -> bool {
    if code_point < 0x80 {
        return (u32::from(b'0')..=u32::from(b'9')).contains(&code_point);
    }
    let after = DIGIT_ZEROS.partition_point(|&zero| zero <= code_point);
    after > 0 && code_point - DIGIT_ZEROS[after - 1] < 10
}

/// `Character.isLetterOrDigit`.
fn is_letter_or_digit(code_point: u32) -> bool {
    is_letter(code_point) || is_digit(code_point)
}

/// Kotlin's `Char.isWhitespace`: `Character.isWhitespace` or `Character.isSpaceChar`.
fn is_whitespace(code_point: u32) -> bool {
    as_char(code_point).is_some_and(|c| c.is_whitespace() && c != '\u{85}' || ('\u{1C}'..='\u{1F}').contains(&c))
}

/// `Character.isIdeographic`.
fn is_ideographic(code_point: u32) -> bool {
    in_ranges(IDEOGRAPHIC, code_point)
}

/// `Character.toUpperCase(char)`: the simple uppercase mapping of a UTF-16 unit.
fn to_upper_case(unit: u16) -> u16 {
    let Some(c) = as_char(unit.into()) else { return unit };
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(only), None) => u16::try_from(u32::from(only)).unwrap_or(unit),
        // The Greek letters with ypogegrammeni have several characters in full uppercase, and
        // their prosgegrammeni form in the simple mapping.
        _ => match unit {
            0x1F80..=0x1F87 | 0x1F90..=0x1F97 | 0x1FA0..=0x1FA7 => unit + 8,
            0x1FB3 | 0x1FC3 | 0x1FF3 => unit + 9,
            _ => unit,
        },
    }
}

/// `Character.toLowerCase(char)`: the simple lowercase mapping of a UTF-16 unit.
fn to_lower_case(unit: u16) -> u16 {
    let Some(c) = as_char(unit.into()) else { return unit };
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) => u16::try_from(u32::from(only)).unwrap_or(unit),
        // 'İ' is "i̇" in full lowercase and 'i' in the simple mapping.
        _ if unit == 0x130 => u16::from(b'i'),
        _ => unit,
    }
}

/// Whether `code_point` is in one of `ranges`, sorted inclusive ranges.
fn in_ranges(ranges: &[(u32, u32)], code_point: u32) -> bool {
    let after = ranges.partition_point(|&(first, _)| first <= code_point);
    after > 0 && code_point <= ranges[after - 1].1
}

/// The zero of each run of decimal digits (`Nd`), from the Unicode Character Database 17.0.
#[rustfmt::skip]
const DIGIT_ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6,
    0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50,
    0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10, 0x104A0,
    0x10D30, 0x10D40, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650,
    0x116C0, 0x116D0, 0x116DA, 0x11730, 0x118E0, 0x11950, 0x11BF0, 0x11C50, 0x11D50, 0x11DA0,
    0x11DE0, 0x11F50, 0x16130, 0x16A60, 0x16AC0, 0x16B50, 0x16D70, 0x1CCF0, 0x1D7CE, 0x1D7D8,
    0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0, 0x1E5F1, 0x1E950, 0x1FBF0,
];

/// The `Ideographic` property, from the Unicode Character Database 17.0.
#[rustfmt::skip]
const IDEOGRAPHIC: &[(u32, u32)] = &[
    (0x3006, 0x3007), (0x3021, 0x3029), (0x3038, 0x303A), (0x3400, 0x4DBF), (0x4E00, 0x9FFF),
    (0xF900, 0xFA6D), (0xFA70, 0xFAD9), (0x16FE4, 0x16FE4), (0x17000, 0x18CD5), (0x18CFF, 0x18D1E),
    (0x18D80, 0x18DF2), (0x1B170, 0x1B2FB), (0x20000, 0x2A6DF), (0x2A700, 0x2B81D), (0x2B820, 0x2CEAD),
    (0x2CEB0, 0x2EBE0), (0x2EBF0, 0x2EE5D), (0x2F800, 0x2FA1D), (0x30000, 0x3134A), (0x31350, 0x33479),
];

/// The letters of the Hiragana script, from the Unicode Character Database 17.0.
#[rustfmt::skip]
const HIRAGANA_LETTERS: &[(u32, u32)] = &[
    (0x3041, 0x3096), (0x309D, 0x309F), (0x1B001, 0x1B11F), (0x1B132, 0x1B132), (0x1B150, 0x1B152),
];

/// The letters of the Katakana script, from the Unicode Character Database 17.0.
#[rustfmt::skip]
const KATAKANA_LETTERS: &[(u32, u32)] = &[
    (0x30A1, 0x30FA), (0x30FD, 0x30FF), (0x31F0, 0x31FF), (0xFF66, 0xFF6F), (0xFF71, 0xFF9D),
    (0x1AFF0, 0x1AFF3), (0x1AFF5, 0x1AFFB), (0x1AFFD, 0x1AFFE), (0x1B000, 0x1B000), (0x1B120, 0x1B122),
    (0x1B155, 0x1B155), (0x1B164, 0x1B167),
];

/// The letters and digits of the Common script, from the Unicode Character Database 13.0. The
/// mathematical alphanumeric symbols are one range: the other characters between them are no
/// letters or digits.
#[rustfmt::skip]
const COMMON_LETTERS_AND_DIGITS: &[(u32, u32)] = &[
    (0x30, 0x39), (0xB5, 0xB5), (0x2B9, 0x2C1), (0x2C6, 0x2D1), (0x2EC, 0x2EC), (0x2EE, 0x2EE),
    (0x374, 0x374), (0x640, 0x640), (0x1CE9, 0x1CEC), (0x1CEE, 0x1CF3), (0x1CF5, 0x1CF6), (0x1CFA, 0x1CFA),
    (0x2102, 0x2102), (0x2107, 0x2107), (0x210A, 0x2113), (0x2115, 0x2115), (0x2119, 0x211D), (0x2124, 0x2124),
    (0x2128, 0x2128), (0x212C, 0x212D), (0x212F, 0x2131), (0x2133, 0x2139), (0x213C, 0x213F), (0x2145, 0x2149),
    (0x2E2F, 0x2E2F), (0x3006, 0x3006), (0x3031, 0x3035), (0x303C, 0x303C), (0x30FC, 0x30FC), (0xA717, 0xA71F),
    (0xA788, 0xA788), (0xA9CF, 0xA9CF), (0xFF10, 0xFF19), (0xFF70, 0xFF70), (0xFF9E, 0xFF9F), (0x16FE3, 0x16FE3),
    (0x1D400, 0x1D7FF), (0x1FBF0, 0x1FBF9),
];

#[cfg(test)]
mod tests {
    // NameUtilMatchingTest. Its matchers are `FixingLayoutMatcher`s with the Russian layout, as
    // `MatcherBuilder::build` makes them.
    use super::*;

    /// `testMatchingAllOccurrences`, and `AllOccurrencesMatcherTest`.
    #[test]
    fn all_occurrences() {
        let matches = |pattern: &str, name: &str| MatcherBuilder::new(pattern).all_occurrences().build().matching_fragments(name);
        assert_eq!(matches("*e", "some text"), Some(vec![3..4, 6..7]));
        assert_eq!(matches("*fooBar", "fooBarFooBar"), Some(vec![0..6, 6..12]));
        assert_eq!(matches("*fooBar", "fooBarFooBuzzBar"), Some(vec![0..6, 6..9, 13..16]));
        assert_eq!(matches("*fooBar", "fooBarBuzzFoo"), Some(vec![0..6]));
        assert_eq!(matches("*foo", "fooFooFOO"), Some(vec![0..3, 3..6, 6..9]));
        assert_eq!(matches("*foo", "bar"), None);
        assert_eq!(matches("", "bar"), Some(vec![]));
    }

    #[test]
    fn preferring_start_matches_adds_its_weight() {
        let (plain, start) = (MatcherBuilder::new("*log"), MatcherBuilder::new("*log").preferring_start_matches());
        let degree = |builder: &MatcherBuilder, name| builder.build().matching_degree(name);
        assert_eq!(degree(&start, "Log Settings"), degree(&plain, "Log Settings") + START_MATCH_WEIGHT);
        assert_eq!(degree(&start, "Show Log"), degree(&plain, "Show Log"));
        assert_eq!(degree(&start, "Commit"), degree(&plain, "Commit"));
    }

    fn matcher(pattern: &str, matching_mode: MatchingMode) -> MinusculeMatcher {
        MatcherBuilder::new(pattern).with_matching_mode(matching_mode).build()
    }

    fn case_sensitive_matcher(pattern: &str) -> MinusculeMatcher {
        matcher(pattern, MatchingMode::MatchCase)
    }

    fn case_insensitive_matcher(pattern: &str) -> MinusculeMatcher {
        matcher(pattern, MatchingMode::IgnoreCase)
    }

    fn first_letter_matcher(pattern: &str) -> MinusculeMatcher {
        matcher(pattern, MatchingMode::FirstLetter)
    }

    #[track_caller]
    fn assert_matches(pattern: &str, name: &str) {
        assert!(case_insensitive_matcher(pattern).matches(name), "{pattern} doesn't match {name}!!!");
    }

    #[track_caller]
    fn assert_doesnt_match(pattern: &str, name: &str) {
        assert!(!case_insensitive_matcher(pattern).matches(name), "{pattern} matches {name}!!!");
    }

    /// `assertPreference`, whose matching mode defaults to `FIRST_LETTER`.
    #[track_caller]
    fn assert_preference(pattern: &str, less: &str, more: &str) {
        assert_preference_in(pattern, less, more, MatchingMode::FirstLetter);
    }

    #[track_caller]
    fn assert_preference_in(pattern: &str, less: &str, more: &str, matching_mode: MatchingMode) {
        let matcher = matcher(pattern, matching_mode);
        let (i_less, i_more) = (matcher.matching_degree(less), matcher.matching_degree(more));
        assert!(i_less < i_more, "{i_less}>={i_more}; {less}>={more}");
    }

    #[track_caller]
    fn assert_no_preference(pattern: &str, name1: &str, name2: &str, matching_mode: MatchingMode) {
        let matcher = matcher(pattern, matching_mode);
        assert_eq!(matcher.matching_degree(name1), matcher.matching_degree(name2));
    }

    #[test]
    fn simple_cases() {
        assert_matches("N", "NameUtilTest");
        assert_matches("NU", "NameUtilTest");
        assert_matches("NUT", "NameUtilTest");
        assert_matches("NaUT", "NameUtilTest");
        assert_doesnt_match("NeUT", "NameUtilTest");
        assert_doesnt_match("NaUTa", "NameUtilTest");
        assert_matches("NaUtT", "NameUtilTest");
        assert_matches("NaUtT", "NameUtilTest");
        assert_matches("NaUtTe", "NameUtilTest");
        assert_matches("AACl", "AAClass");
        assert_matches("ZZZ", "ZZZZZZZZZZ");
    }

    #[test]
    fn empty_prefix() {
        assert_matches("", "");
        assert_matches("", "asdfs");
    }

    #[test]
    fn skip_words() {
        assert_matches("nt", "NameUtilTest");
        assert_matches("repl map", "ReplacePathToMacroMap");
        assert_matches("replmap", "ReplacePathToMacroMap");
        assert_matches("CertificateEx", "CertificateEncodingException");
        assert_doesnt_match("ABCD", "AbstractButton.DISABLED_ICON_CHANGED_PROPERTY");

        assert_matches("templipa", "template_impl_template_list_panel");
        assert_matches("templistpa", "template_impl_template_list_panel");
    }

    #[test]
    fn simple_cases_with_first_lowercased() {
        assert_matches("N", "nameUtilTest");
        assert_doesnt_match("N", "anameUtilTest");
        assert_matches("NU", "nameUtilTest");
        assert_doesnt_match("NU", "anameUtilTest");
        assert_matches("NUT", "nameUtilTest");
        assert_matches("NaUT", "nameUtilTest");
        assert_doesnt_match("NeUT", "nameUtilTest");
        assert_doesnt_match("NaUTa", "nameUtilTest");
        assert_matches("NaUtT", "nameUtilTest");
        assert_matches("NaUtT", "nameUtilTest");
        assert_matches("NaUtTe", "nameUtilTest");
    }

    #[test]
    fn space_delimiters() {
        assert_matches("Na Ut Te", "name util test");
        assert_matches("Na Ut Te", "name Util Test");
        assert_doesnt_match("Na Ut Ta", "name Util Test");
        assert_matches("na ut te", "name util test");

        assert_matches("na ut", "name_util_test");
        assert_matches("na te", "name_util_test");
        assert_doesnt_match("na ti", "name_util_test");

        assert_doesnt_match("alias imple", "alias simple");
        assert_doesnt_match("alias mple", "alias simple");
        assert_doesnt_match("alias nother", "alias another");
    }

    #[test]
    fn xml_completion() {
        assert_doesnt_match("N_T", "NameUtilTest");
        assert_matches("ORGS_ACC", "ORGS_POSITION_ACCOUNTABILITY");
        assert_matches("ORGS-ACC", "ORGS-POSITION_ACCOUNTABILITY");
        assert_matches("ORGS.ACC", "ORGS.POSITION_ACCOUNTABILITY");
    }

    #[test]
    fn star_false_positive() {
        assert_doesnt_match("ar*l*p", "AbstractResponseHandler");
    }

    #[test]
    fn underscore_style() {
        assert_matches("N_U_T", "NAME_UTIL_TEST");
        assert_matches("NUT", "NAME_UTIL_TEST");
        assert_doesnt_match("NUT", "NameutilTest");
    }

    #[test]
    fn all_uppercase() {
        assert_matches("NOS", "NetOutputStream");
    }

    #[test]
    fn common_file_name_conventions() {
        // See IDEADEV-12310.
        assert_matches("BLWN", "base_layout_without_navigation.xhtml");
        assert_matches("BLWN", "base-layout-without-navigation.xhtml");
        assert_matches("FC", "faces-config.xml");
        assert_matches("ARS", "activity_report_summary.jsp");
        assert_matches("AD", "arrow_down.gif");
        assert_matches("VL", "vehicle-listings.css");

        assert_matches("ARS.j", "activity_report_summary.jsp");
        assert_doesnt_match("ARS.j", "activity_report_summary.xml");
        assert_doesnt_match("ARS.j", "activity_report_summary_justsometingwrong.xml");

        assert_matches("foo.goo", "foo.bar.goo");
        assert_doesnt_match("*.ico", "sm.th.iks.concierge");
    }

    #[test]
    fn space_for_any_words_in_between() {
        assert_matches("fo bar", "fooBar");
        assert_matches("foo bar", "fooBar");
        assert_matches("foo bar", "fooGooBar");
        assert_matches("foo bar", "fooGoo bar");
        assert_doesnt_match(" b", "fbi");
        assert_doesnt_match(" for", "performAction");
        assert!(case_insensitive_matcher(" us").matches("getUsage"));
        assert!(case_insensitive_matcher(" us").matches("getMyUsage"));
    }

    #[test]
    fn filenames_with_dots_and_spaces() {
        assert_matches("Google Test.html", "Google Test Test.cc.html");
        assert_matches("Google.html", "Google Test Test.cc.html");
        assert_matches("Google .html", "Google Test Test.cc.html");
        assert_matches("Google Test*.html", "Google Test Test.cc.html");
    }

    #[test]
    fn start_dot() {
        assert_matches("A*.html", "A.html");
        assert_matches("A*.html", "Abc.html");
        assert_matches("A*.html", "after.html");
        assert_doesnt_match("A*.html", "10_after.html");
    }

    #[test]
    fn ideadev15503() {
        assert_matches("AR.jsp", "add_relationship.jsp");
        assert_matches("AR.jsp", "advanced_rule.jsp");
        assert_matches("AR.jsp", "alarm_reduction.jsp");
        assert_matches("AR.jsp", "audiot_report.jsp");
        assert_matches("AR.jsp", "audiot_r.jsp");

        assert_matches("AR.jsp", "alarm_rule_action.jsp");
        assert_matches("AR.jsp", "alarm_rule_admin.jsp");
        assert_matches("AR.jsp", "alarm_rule_administration.jsp");
        assert_matches("AR.jsp", "alarm_rule_controller.jsp");
        assert_matches("AR.jsp", "alarm_rule_frame.jsp");
        assert_matches("AR.jsp", "alarm_rule_severity.jsp");

        assert_matches("AR.jsp", "AddRelationship.jsp");
        assert_matches("AR.jsp", "AdvancedRule.jsp");
        assert_matches("AR.jsp", "AlarmReduction.jsp");
        assert_matches("AR.jsp", "AudiotReport.jsp");
        assert_matches("AR.jsp", "AudiotR.jsp");

        assert_matches("AR.jsp", "AlarmRuleAction.jsp");
        assert_matches("AR.jsp", "AlarmRuleAdmin.jsp");
        assert_matches("AR.jsp", "AlarmRuleAdministration.jsp");
        assert_matches("AR.jsp", "AlarmRuleController.jsp");
        assert_matches("AR.jsp", "AlarmRuleFrame.jsp");
        assert_matches("AR.jsp", "AlarmRuleSeverity.jsp");
    }

    #[test]
    fn skip_dot() {
        assert_matches("ja", "jquery.autocomplete.js");
        assert_doesnt_match("ja.js", "jquery.autocomplete.js");
        assert_matches("jajs", "jquery.autocomplete.js");
        assert_matches("jjs", "jquery.autocomplete.js");
        assert_matches("j.js", "jquery.autocomplete.js");
        assert_doesnt_match("j.ajs", "jquery.autocomplete.js");
        assert_matches("oracle.bnf", "oracle-11.2.bnf");
        assert_matches("*foo.*bar", "foo.b.bar");
    }

    #[test]
    fn no_extension() {
        assert_matches("#.p", "#.php");
        assert_matches("#", "#.php");
        assert_matches("a", "a.php");
    }

    #[test]
    fn ignore_case_when_complete_match() {
        assert_matches("comboBox", "combobox");
        assert_matches("combobox", "comboBox");
    }

    #[test]
    fn starts_with_dot() {
        assert_matches(".foo", ".foo");
    }

    #[test]
    fn proper_dot_escaping() {
        assert_matches("*inspection*.pro", "InspectionsBundle.properties");
        assert_doesnt_match("*inspection*.pro", "InspectionsInProgress.png");
    }

    #[test]
    fn leading_underscore() {
        assert_doesnt_match("form", "_form.html.erb");
        assert_matches("_form", "_form.html.erb");
        assert_matches("_form", "__form");
        assert!(first_letter_matcher("_form").matches("__form"));
    }

    #[test]
    fn lower_case_words() {
        assert_matches("uct", "unit_controller_test");
        assert_matches("unictest", "unit_controller_test");
        assert_matches("uc", "unit_controller_test");
        assert_doesnt_match("nc", "unit_controller_test");
        assert_doesnt_match("utc", "unit_controller_test");
    }

    #[test]
    fn objective_c_cases() {
        assert_matches("h*:", "h:aaa");
        assert_matches("h:", "h:aaa");
        assert_matches("text:sh", "textField:shouldChangeCharactersInRange:replacementString:");
        assert_matches("abc", "aaa:bbb:ccc");
        assert_matches("textField:sh", "textField:shouldChangeCharactersInRange:replacementString:");
        assert_matches("text*:sh", "textField:shouldChangeCharactersInRange:replacementString:");
    }

    #[test]
    fn middle_matching_minimum_two_consecutive_letters_in_word_middle() {
        assert_matches("*fo", "reformat");
        assert_matches("*f", "reFormat");
        assert_matches("*f", "format");
        assert_matches("*f", "Format");
        assert_matches("*Stri", "string");
        assert_matches("*f", "reformat");
        assert_matches("*f", "reformatCode");
        assert_doesnt_match("*fc", "reformatCode");
        assert_doesnt_match("*foc", "reformatCode");
        assert_matches("*forc", "reformatCode");
        assert_doesnt_match("*sTC", "LazyClassTypeConstructor");

        assert_doesnt_match("*Icon", "LEADING_CONSTRUCTOR");
        assert_matches("*I", "LEADING_CONSTRUCTOR");
        assert_matches("*i", "LEADING_CONSTRUCTOR");
        assert_matches("*in", "LEADING_CONSTRUCTOR");
        assert_matches("*ing", "LEADING_CONSTRUCTOR");
        assert_doesnt_match("*inc", "LEADING_CONSTRUCTOR");
        assert_doesnt_match("*ico", "drawLinePickedOut");

        assert_matches("*l", "AppDelegate");
        assert_matches("*le", "AppDelegate");
        assert_matches("*leg", "AppDelegate");
    }

    #[test]
    fn middle_matching_underscore() {
        assert_matches("*_dark", "collapseAll_dark.png");
        assert_matches("*_dark.png", "collapseAll_dark.png");
        assert_matches("**_dark.png", "collapseAll_dark.png");
        assert!(first_letter_matcher("*_DARK").matches("A_DARK.png"));
    }

    #[test]
    fn middle_matching() {
        assert_matches("*zz*", "ListConfigzzKey");
        assert_matches("*zz", "ListConfigzzKey");
        assert!(case_insensitive_matcher("*old").matches("folder"));
        assert_matches("SWU*H*7", "SWUpgradeHdlrFSPR7Test");
        assert_matches("SWU*H*R", "SWUpgradeHdlrFSPR7Test");
        assert_matches("SWU*H*R", "SWUPGRADEHDLRFSPR7TEST");
        assert_matches("*git", "GitBlaBla");
        assert_matches("*Git", "GitBlaBla");
        assert_doesnt_match("*get*A", "getClass");
        assert_matches("*git", "BlaGitBla");
        assert_matches("*Git", "BlaGitBla");
        assert!(first_letter_matcher("*Git").matches("BlagitBla"));
        assert_matches("*git", "BlagitBla");
        assert_matches("*Git*", "AtpGenerationItem");
        assert_matches("Collec*Util*", "CollectionUtils");
        assert_matches("Collec*Util*", "CollectionUtilsTest");
        assert!(case_insensitive_matcher("*us").matches("usage"));
        assert!(case_insensitive_matcher(" us").matches("usage"));
        assert!(case_insensitive_matcher(" fo. ba").matches("getFoo.getBar"));
        assert_matches(" File. sepa", "File.separator");
        assert_matches(" File. sepa", "File._separator");
        assert_matches(" File. _sepa", "File._separator");
        assert_matches(" _fo", "_foo");
        assert_matches("*BComp", "BaseComponent");
    }

    #[test]
    fn uppercase_prefix_with_middle_matching() {
        assert_matches("*OS", "ios");
        assert_matches("*OS", "IOS");
        assert_matches("*OS", "osx");
        assert_matches("*OS", "OSX");

        assert!(first_letter_matcher("*I").matches("ID"));
        assert!(!first_letter_matcher("*I").matches("id"));
    }

    #[test]
    fn asterisk_ending_inside_uppercase_word() {
        assert_matches("*LRUMap", "SLRUMap");
    }

    #[test]
    fn middle_matching_first_letter_sensitive() {
        assert!(first_letter_matcher(" cl").matches("getClass"));
        assert!(!first_letter_matcher(" EUC-").matches("x-EUC-TW"));
        assert!(first_letter_matcher(" a").matches("aaa"));
        assert!(!first_letter_matcher(" a").matches("Aaa"));
        assert!(!first_letter_matcher(" a").matches("Aaa"));
        assert!(!first_letter_matcher(" _bl").matches("_top"));
        assert!(!first_letter_matcher("*Ch").matches("char"));
        assert!(first_letter_matcher("*Codes").matches("CFLocaleCopyISOCountryCodes"));
        assert!(!first_letter_matcher("*codes").matches("CFLocaleCopyISOCountryCodes"));
        assert!(first_letter_matcher("*codes").matches("getCFLocaleCopyISOCountryCodes"));
        assert!(first_letter_matcher("*Bcomp").matches("BaseComponent"));
    }

    #[test]
    fn prefer_camel_humps_to_all_uppers() {
        assert_preference("ProVi", "PROVIDER", "ProjectView");
    }

    #[test]
    fn space_in_completion_prefix() {
        assert!(case_insensitive_matcher("create ").matches("create module"));
    }

    #[test]
    fn long() {
        assert_matches(
            "Product.findByDateAndNameGreaterThanEqualsAndQualityGreaterThanEqual",
            "Product.findByDateAndNameGreaterThanEqualsAndQualityGreaterThanEqualsIntellijIdeaRulezzz",
        );
    }

    #[test]
    fn long_with_space_matches_itself() {
        let s = "the class with its attributes mapped to fields of records parsed by an {@link AbstractParser} or \
                 written by an {@link AbstractWriter}.";
        let fragments = case_insensitive_matcher(s).matching_fragments(s);
        assert_eq!(fragments, Some(vec![0..s.len()]));
    }

    #[test]
    fn upper_case_matches_lower_case() {
        assert_matches("ABC_B.C", "abc_b.c");
    }

    #[test]
    fn lower_case_humps() {
        assert_matches("foo", "foo");
        assert_doesnt_match("foo", "fxoo");
        assert_matches("foo", "fOo");
        assert_matches("foo", "fxOo");
        assert_matches("foo", "fXOo");
        assert_matches("fOo", "foo");
        assert_doesnt_match("fOo", "FaOaOaXXXX");
        assert_matches("ncdfoe", "NoClassDefFoundException");
        assert_matches("fob", "FOO_BAR");
        assert_matches("fo_b", "FOO_BAR");
        assert_matches("fob", "FOO BAR");
        assert_matches("fo b", "FOO BAR");
        assert_matches("AACl", "AAClass");
        assert_matches("ZZZ", "ZZZZZZZZZZ");
        assert_matches("em", "emptyList");
        assert_matches("bui", "BuildConfig.groovy");
        assert_matches("buico", "BuildConfig.groovy");
        assert_matches("buico.gr", "BuildConfig.groovy");
        assert_matches("bui.gr", "BuildConfig.groovy");
        assert_matches("*fz", "azzzfzzz");

        assert_matches("WebLogic", "Weblogic");
        assert_matches("WebLOgic", "WebLogic");
        assert_matches("WEbLogic", "WebLogic");
        assert_doesnt_match("WebLogic", "Webologic");

        assert_matches("Wlo", "WebLogic");
    }

    #[test]
    fn final_space() {
        assert_matches("a ", "alpha + beta");
        assert_matches("a ", "a ");
        assert_matches("a ", "a");
        assert_matches("GrDebT ", "GroovyDebuggerTest");
        assert_doesnt_match("grdebT ", "GroovyDebuggerTest");
        assert_doesnt_match("grdebt ", "GroovyDebuggerTest");
        assert_matches("Foo ", "Foo");
        assert_doesnt_match("Foo ", "FooBar");
        assert_doesnt_match("Foo ", "Foox");
        assert_doesnt_match("Collections ", "CollectionSplitter");
        assert_matches("CollectionS ", "CollectionSplitter");
        assert_matches("*run ", "in Runnable.run");

        assert_doesnt_match("*l ", "AppDelegate");
        assert_doesnt_match("*le ", "AppDelegate");
        assert_doesnt_match("*leg ", "AppDelegate");
    }

    #[test]
    fn digits() {
        assert_matches("foba4", "FooBar4");
        assert_matches("foba", "Foo4Bar");
        assert_matches("*TEST-* ", "TEST-001");
        assert_matches("*TEST-0* ", "TEST-001");
        assert_matches("*v2 ", "VARCHAR2");
        assert_matches("smart8co", "SmartType18CompletionTest");
        assert_matches("smart8co", "smart18completion");
    }

    #[test]
    fn do_not_allow_digits_between_matching_digits() {
        assert_doesnt_match("*012", "001122");
        assert_matches("012", "0a1_22");
    }

    #[test]
    fn special_symbols() {
        assert_matches("a@b", "a@bc");
        assert_doesnt_match("*@in", "a int");

        assert_matches("a/text", "a/Text");
        assert_matches("a/text", "a/bbbText");
    }

    #[test]
    fn minuscule_first_letter() {
        assert!(first_letter_matcher("WebLogic").matches("WebLogic"));
        assert!(!first_letter_matcher("webLogic").matches("WebLogic"));
        assert!(first_letter_matcher("cL").matches("class"));
        assert!(first_letter_matcher("CL").matches("Class"));
        assert!(first_letter_matcher("Cl").matches("CoreLoader"));
        assert!(!first_letter_matcher("abc").matches("_abc"));
    }

    #[test]
    fn minuscule_all_important() {
        assert!(case_sensitive_matcher("WebLogic").matches("WebLogic"));
        assert!(!case_sensitive_matcher("webLogic").matches("weblogic"));
        assert!(!case_sensitive_matcher("FOO").matches("foo"));
        assert!(!case_sensitive_matcher("foo").matches("fOO"));
        assert!(!case_sensitive_matcher("Wl").matches("WebLogic"));
        assert!(case_sensitive_matcher("WL").matches("WebLogic"));
        assert!(!case_sensitive_matcher("WL").matches("Weblogic"));
        assert!(!case_sensitive_matcher("WL").matches("weblogic"));
        assert!(!case_sensitive_matcher("webLogic").matches("WebLogic"));
        assert!(!case_sensitive_matcher("Str").matches("SomeThingRidiculous"));
        assert!(!case_sensitive_matcher("*list*").matches("List"));
        assert!(!case_sensitive_matcher("*list*").matches("AbstractList"));
        assert!(!case_sensitive_matcher("java.util.list").matches("java.util.List"));
        assert!(!case_sensitive_matcher("java.util.list").matches("java.util.AbstractList"));
    }

    #[test]
    fn matching_fragments() {
        let sample = "NoClassDefFoundException";
        //            0 2    7  10   15    21
        assert_eq!(case_insensitive_matcher("ncldfou*ion").matching_fragments(sample), Some(vec![0..1, 2..4, 7..8, 10..13, 21..24]));

        let sample = "doGet(HttpServletRequest, HttpServletResponse):void";
        //            0                     22
        assert_eq!(case_insensitive_matcher("d*st").matching_fragments(sample), Some(vec![0..1, 22..24]));
        assert_eq!(case_insensitive_matcher("doge*st").matching_fragments(sample), Some(vec![0..4, 22..24]));

        let sample = "_test";
        assert_eq!(case_insensitive_matcher("_").matching_fragments(sample), Some(vec![0..1]));
        assert_eq!(case_insensitive_matcher("_t").matching_fragments(sample), Some(vec![0..2]));
    }

    #[test]
    fn matching_fragments_sorted() {
        let sample = "SWUPGRADEHDLRFSPR7TEST";
        //            0        9  12
        assert_eq!(case_insensitive_matcher("SWU*H*R").matching_fragments(sample), Some(vec![0..3, 9..10, 12..13]));
    }

    #[test]
    fn prefer_caps_matching() {
        let sample = "getCurrentUser";
        //            0   4     10
        assert_eq!(case_insensitive_matcher("getCU").matching_fragments(sample), Some(vec![0..4, 10..11]));
    }

    #[test]
    fn plus_or_minus_in_the_pattern_should_allow_to_be_space_surrounded() {
        assert_matches("a+b", "alpha+beta");
        assert_matches("a+b", "alpha_gamma+beta");
        assert_matches("a+b", "alpha + beta");
        assert_matches("Foo+", "Foo+Bar.txt");
        assert_matches("Foo+", "Foo + Bar.txt");
        assert_matches("a", "alpha+beta");
        assert_matches("*b", "alpha+beta");
        assert_matches("a + b", "alpha+beta");
        assert_matches("a+", "alpha+beta");
        assert_doesnt_match("a ", "alpha+beta");
        assert_matches("", "alpha+beta");
        assert_matches("*+ b", "alpha+beta");
        assert_doesnt_match("d+g", "alphaDelta+betaGamma");
        assert_matches("*d+g", "alphaDelta+betaGamma");

        assert_matches("a-b", "alpha-beta");
        assert_matches("a-b", "alpha - beta");
    }

    #[test]
    fn matching_degree() {
        assert_preference_in("jscote", "JsfCompletionTest", "JSCompletionTest", MatchingMode::IgnoreCase);
        assert_preference("OCO", "OneCoolObject", "OCObject");
        assert_preference("MUp", "MavenUmlProvider", "MarkUp");
        assert_preference("MUP", "MarkUp", "MavenUmlProvider");
        assert_preference("CertificateExce", "CertificateEncodingException", "CertificateException");
        assert_preference_in("boo", "Boolean", "boolean", MatchingMode::IgnoreCase);
        assert_preference_in("Boo", "boolean", "Boolean", MatchingMode::IgnoreCase);
        assert_preference("getCU", "getCurrentSomething", "getCurrentUser");
        assert_preference("cL", "class", "coreLoader");
        assert_preference("cL", "class", "classLoader");
        assert_preference_in("inse", "InstrumentationError", "intSet", MatchingMode::IgnoreCase);
        assert_preference_in("String", "STRING", "String", MatchingMode::IgnoreCase);
        assert_preference_in("*String", "STRING", "String", MatchingMode::IgnoreCase);
    }

    #[test]
    fn prefer_adjacent_words() {
        assert_preference_in("*psfi", "PsiJavaFileBaseImpl", "PsiFileImpl", MatchingMode::IgnoreCase);
    }

    #[test]
    fn prefer_matches_to_the_end() {
        assert_preference_in("*e", "fileIndex", "file", MatchingMode::IgnoreCase);
    }

    #[test]
    fn preferences() {
        assert_preference_in(" fb", "FooBar", "_fooBar", MatchingMode::IgnoreCase);
        assert_preference("*foo", "barFoo", "foobar");
        assert_preference("*fo", "barfoo", "barFoo");
        assert_preference("*fo", "barfoo", "foo");
        assert_preference_in("*fo", "asdfo", "Foo", MatchingMode::IgnoreCase);
        assert_preference_in(" sto", "StackOverflowError", "ArrayStoreException", MatchingMode::IgnoreCase);
        assert_preference_in(" EUC-", "x-EUC-TW", "EUC-JP", MatchingMode::FirstLetter);
        assert_preference_in(" boo", "Boolean", "boolean", MatchingMode::IgnoreCase);
        assert_preference_in(" Boo", "boolean", "Boolean", MatchingMode::IgnoreCase);
        assert_preference("ob", "oci_bind_array_by_name", "obj");
        assert_no_preference("en", "ENABLED", "Enum", MatchingMode::IgnoreCase);
    }

    #[test]
    fn honor_first_letter_case_in_completion() {
        let matcher = matcher("*pim", MatchingMode::IgnoreCase);
        let i_less = matcher.matching_degree_with_start_case("PImageDecoder", true);
        let i_more = matcher.matching_degree_with_start_case("posIdMap", true);
        assert!(i_less < i_more);
    }

    #[test]
    fn prefer_word_boundary_match() {
        assert_preference_in("*ap", "add_profile", "application", MatchingMode::IgnoreCase);
        assert_preference("*les", "configureByFiles", "getLookupElementStrings");
        assert_preference_in("*les", "configureByFiles", "getLookupElementStrings", MatchingMode::IgnoreCase);
        assert_preference_in("*ea", "LEADING", "NORTH_EAST", MatchingMode::IgnoreCase);

        assert_preference_in("*Icon", "isControlKeyDown", "getErrorIcon", MatchingMode::IgnoreCase);
        assert_preference_in("*icon", "isControlKeyDown", "getErrorIcon", MatchingMode::IgnoreCase);

        assert_preference_in("*Icon", "getInitControl", "getErrorIcon", MatchingMode::IgnoreCase);
        assert_preference_in("*icon", "getInitControl", "getErrorIcon", MatchingMode::IgnoreCase);
    }

    #[test]
    fn prefer_no_word_skipping() {
        assert_preference_in("CBP", "CustomProcessBP", "ComputationBatchProcess", MatchingMode::IgnoreCase);
    }

    #[test]
    fn word_length_does_not_matter() {
        assert_no_preference("PropComp", "PropertyComponent", "PropertiesComponent", MatchingMode::IgnoreCase);
    }

    #[test]
    fn match_start_doesnt_matter_for_degree() {
        assert_no_preference(" path", "getAbsolutePath", "findPath", MatchingMode::FirstLetter);
    }

    #[test]
    fn prefer_start_matching() {
        assert_preference_in("*tree", "FooTree", "Tree", MatchingMode::IgnoreCase);
    }

    #[test]
    fn prefer_contiguous_matching() {
        assert_preference_in("*mappablejs", "mappable-js.scope.js", "MappableJs.js", MatchingMode::IgnoreCase);
    }

    #[test]
    fn meaningful_matching_degree() {
        assert!(case_insensitive_matcher(" EUC-").matching_degree("x-EUC-TW") > i32::MIN);
    }

    #[test]
    fn file_patterns() {
        assert_matches("groovy*.jar", "groovy-1.7.jar");
        assert_doesnt_match("*.ico", "a.i.c.o");
    }

    #[test]
    fn caps_may_match_non_caps() {
        assert_matches("PDFRe", "PdfRenderer");
        assert_matches("*pGETPartTimePositionInfo", "dbo.pGetPartTimePositionInfo.sql");
    }

    #[test]
    fn a_capital_after_another_capital_may_match_a_lowercase_letter_because_shift_was_accidentally_held_too_long() {
        assert_matches("USerDefa", "UserDefaults");
        assert_matches("NSUSerDefa", "NSUserDefaults");
        assert_matches("NSUSER", "NSUserDefaults");
        assert_matches("NSUSD", "NSUserDefaults");
        assert_matches("NSUserDEF", "NSUserDefaults");
    }

    #[test]
    fn cyrillic_match() {
        assert_matches("ыек", "String");
    }

    #[test]
    fn camel_hump_wins_over_consecutive_case_mismatch() {
        assert_eq!(case_insensitive_matcher("GEN").matching_fragments("GetExtendedName").map(|f| f.len()), Some(3));

        assert_preference("GEN", "GetName", "GetExtendedName");
        assert_preference("*GEN", "GetName", "GetExtendedName");
    }

    #[test]
    fn lower_case_after_camels() {
        assert_matches("LSTMa", "LineStatusTrackerManager");
    }

    #[test]
    fn properties() {
        assert_matches("*pro", "spring.activemq.pool.configuration.reconnect-on-exception");
    }

    // Jolt's own tests, of the char indexes and the Git branches popup's use.

    #[test]
    fn branch_name_in_popup() {
        let matcher = build_matcher("*feat", MatchingMode::IgnoreCase);
        let name = "origin/feature-x";
        let fragments = matcher.matching_fragments(name);
        assert_eq!(fragments, Some(vec![7..11]));
        assert_eq!(matcher.matching_degree_with_fragments(name, false, fragments.as_deref()), matcher.matching_degree(name));
        assert!(!matcher.is_start_match(name));
        assert!(!matcher.matches("origin/main"));
    }

    #[test]
    fn fragments_are_char_indexes() {
        let matcher = build_matcher("*feat", MatchingMode::IgnoreCase);
        // The emoji is two UTF-16 units and four bytes.
        let name = "\u{1F600} feature";
        let fragments = matcher.matching_fragments(name).unwrap();
        assert_eq!(fragments, vec![2..6]);
        assert_eq!(byte_ranges(name, &fragments), vec![5..9]);
        assert_eq!(&name[5..9], "feat");
        assert_eq!(matcher.matching_degree_with_fragments(name, false, Some(&fragments)), matcher.matching_degree(name));
    }
}
