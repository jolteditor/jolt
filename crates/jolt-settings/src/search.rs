// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/search/SearchableOptionsRegistrarImpl.kt
// - platform/platform-impl/src/com/intellij/ide/ui/search/SearchableOptionIndexLoader.kt
// - platform/platform-impl/src/com/intellij/ide/ui/search/PorterStemmerUtil.java
// - platform/platform-impl/src/com/intellij/ide/ui/search/SearchUtil.kt (processUiLabel)

//! The settings search (`SearchableOptionsRegistrarImpl`): an index from the words of the texts
//! each page shows to the pages, and the lookup of a filter's words in it.
//!
//! IntelliJ builds its index when the product is built, from every page's components. Jolt builds
//! it from the pages it has, each listing the texts it shows (see `pages::search_hits`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use crate::registry::Upstream;

/// The stop words (`search/ignore.txt`), which neither the index nor a filter keeps.
fn stop_words() -> &'static HashSet<String> {
    static WORDS: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    WORDS.get_or_init(|| {
        let file = Upstream::get("platform/platform-resources-en/src/search/ignore.txt");
        let text = file.as_ref().and_then(|file| std::str::from_utf8(&file.data).ok()).unwrap_or_default();
        text.lines().map(str::trim_end).filter(|line| !line.is_empty()).map(str::to_owned).collect()
    })
}

/// `WORD_SEPARATOR_CHARS.split`: the parts between runs of characters other than letters, digits,
/// '-', '#' and '+', as Java's `Pattern.split` gives them: a leading empty part is kept, trailing
/// ones are not.
fn split_words(text: &str) -> Vec<&str> {
    let is_word = |ch: char| ch.is_alphabetic() || ch.is_numeric() || matches!(ch, '-' | '#' | '+');
    let mut parts: Vec<&str> = text.split(|ch: char| !is_word(ch)).collect();
    // Runs of separators split into empty parts between them, which a regex run would not.
    let leading_empty = parts.first().is_some_and(|part| part.is_empty());
    parts.retain(|part| !part.is_empty());
    // The leading empty part is also a trailing one when nothing else is left.
    if leading_empty && !parts.is_empty() {
        parts.insert(0, "");
    }
    parts
}

/// `collectProcessedWordsWithoutStemming`: the lowercase words of `text` that are not stop
/// words, nor stem to one.
pub fn words_without_stemming(text: &str) -> Vec<String> {
    let stop = stop_words();
    let lower = text.to_lowercase();
    let mut words: Vec<String> = Vec::new();
    for word in split_words(&lower) {
        let stem_is_stop = stem(word).is_some_and(|stem| stop.contains(&stem));
        if !stop.contains(word) && !stem_is_stop && !words.iter().any(|known| known == word) {
            words.push(word.to_owned());
        }
    }
    words
}

/// `collectProcessedWords`: the stems of the lowercase words of `text` that are not stop words.
pub fn processed_words(text: &str) -> HashSet<String> {
    let stop = stop_words();
    split_words(&text.to_lowercase()).into_iter().filter(|word| !stop.contains(*word)).filter_map(stem).collect()
}

/// `SearchUtil.isComponentHighlighted`: whether a text a page shows answers the filter: they share
/// a word's stem, or the text contains the filter.
pub fn is_highlighted(text: &str, filter: &str) -> bool {
    is_component_highlighted(text, filter, false)
}

/// The same; with `force` the text must have every word of the filter.
pub fn is_component_highlighted(text: &str, filter: &str, force: bool) -> bool {
    if filter.is_empty() {
        return false;
    }
    let contains = || text.to_lowercase().contains(&filter.to_lowercase());
    let words = processed_words(filter);
    if words.is_empty() {
        return contains();
    }
    let tokens = processed_words(text);
    if force { words.is_subset(&tokens) } else { !words.is_disjoint(&tokens) || contains() }
}

/// `SearchUtil.appendFragments`: the parts of `text` a filter marks: each of the filter's words the
/// text contains, wherever it does, and in what is between, the words with the stem of another.
pub fn marked_ranges(text: &str, filter: &str) -> Vec<Range<usize>> {
    let lower = text.to_lowercase();
    // `quoteStrictOccurrences`, `processFilter`.
    let (strict, rest): (Vec<&str>, Vec<&str>) =
        filter.split(' ').filter(|part| !part.is_empty()).partition(|part| lower.contains(*part) || lower.contains(&part.to_lowercase()));
    let mut found: BTreeMap<usize, usize> = BTreeMap::new();
    for part in strict {
        let part: Vec<char> = part.chars().flat_map(char::to_lowercase).collect();
        let mut from = 0;
        while let Some((start, end)) = find_ignoring_case(text, &part, from) {
            found.insert(start, end);
            from = end;
        }
    }
    let stems = processed_words(&rest.join(" "));
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut position = 0;
    // `appendSelectedWords`.
    let between = |ranges: &mut Vec<Range<usize>>, from: usize, to: usize| {
        let Some(part) = text.get(from..to) else { return };
        for word in part.split(|c: char| !c.is_alphabetic() || c == '-').filter(|word| !word.is_empty()) {
            if stem(&word.to_lowercase()).is_some_and(|stem| stems.contains(&stem)) {
                let start = word.as_ptr() as usize - text.as_ptr() as usize;
                ranges.push(start..start + word.len());
            }
        }
    };
    for (start, end) in found {
        if position > start {
            // The longer of two that overlap.
            if ranges.last().is_some_and(|last| last.len() < end - start) {
                ranges.pop();
            } else {
                continue;
            }
        }
        between(&mut ranges, position, start);
        ranges.push(start..end);
        position = end;
    }
    between(&mut ranges, position, text.len());
    ranges
}

/// `SearchUtil.markup`: the parts of each of `lines`, which are one text, that a filter marks: each of the filter's words that the
/// text contains, and the stems of the others that are stems of the text's words too, wherever they are in it.
pub fn markup_ranges(lines: &[&str], filter: &str) -> Vec<Vec<Range<usize>>> {
    let text = lines.join("\n");
    let lower = text.to_lowercase();
    // `quoteStrictOccurrences`, `processFilter`.
    let (strict, rest): (Vec<&str>, Vec<&str>) = filter.split(' ').filter(|part| !part.is_empty()).partition(|part| lower.contains(*part));
    let stems = processed_words(&rest.join(" "));
    let known = processed_words(&text);
    let mut stems: Vec<&str> = stems.intersection(&known).map(String::as_str).collect();
    stems.sort_unstable();
    let parts: Vec<Vec<char>> = stems
        .into_iter()
        .chain(strict.into_iter().filter(|part| !stop_words().contains(*part)))
        .map(|part| part.chars().flat_map(char::to_lowercase).collect())
        .collect();
    let marked = |line: &&str| {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for part in &parts {
            let mut from = 0;
            while let Some((start, end)) = find_ignoring_case(line, part, from) {
                // One that is partly marked already has a tag in it, and so isn't found.
                if ranges.iter().all(|range| range.end <= start || end <= range.start) {
                    ranges.push(start..end);
                }
                from = end;
            }
        }
        ranges.sort_unstable_by_key(|range| range.start);
        ranges
    };
    lines.iter().map(marked).collect()
}

/// `isMatch`: whether `text` has all of `words`, which are stems, as words or as parts of them.
pub fn has_words(words: &HashSet<String>, text: &str) -> bool {
    let (known, lower) = (processed_words(text), text.to_lowercase());
    words.iter().all(|word| known.contains(word) || lower.contains(word.as_str()))
}

/// Where the lowercase `part` next is in `text` from `from`, as bytes.
fn find_ignoring_case(text: &str, part: &[char], from: usize) -> Option<(usize, usize)> {
    text[from..].char_indices().map(|(offset, _)| from + offset).find_map(|start| {
        let mut chars = text[start..].char_indices();
        let mut end = start;
        for expected in part {
            let (offset, c) = chars.next()?;
            if c.to_lowercase().next() != Some(*expected) {
                return None;
            }
            end = start + offset + c.len_utf8();
        }
        (end > start).then_some((start, end))
    })
}

/// The search index (`MySearchableOptionProcessor.storage`): each word to the pages that show it.
#[derive(Default)]
pub struct SearchIndex {
    words: HashMap<String, HashSet<&'static str>>,
}

impl SearchIndex {
    /// Adds a text a page shows (`processUiLabel`, then `putOptionWithHelpId`): HTML tags become
    /// spaces, and each word that is not a stop word, and stems, indexes the page.
    pub fn add(&mut self, page: &'static str, text: &str) {
        let stop = stop_words();
        let text = strip_html(text).to_lowercase();
        for word in split_words(&text) {
            if stop.contains(word) {
                continue;
            }
            match stem(word) {
                Some(stem) if !stop.contains(&stem) => {}
                _ => continue,
            }
            self.words.entry(word.to_owned()).or_default().insert(page);
        }
    }

    /// The pages that have, for every word of the filter, a word starting with it or its stem
    /// (`findConfigurablesByDescriptions`); `None` when a word has no stem, which finds nothing.
    pub fn pages(&self, filter: &str) -> Option<HashSet<&'static str>> {
        let lower = filter.trim().to_lowercase();
        let mut prefixes = words_without_stemming(&lower);
        if prefixes.is_empty() {
            // Only stop words: their parts, as they are.
            prefixes = split_words(&lower).into_iter().map(str::to_owned).collect();
            if prefixes.is_empty() {
                prefixes.push(filter.to_owned());
            }
        }
        let mut result: Option<HashSet<&'static str>> = None;
        for prefix in &prefixes {
            let stemmed = stem(prefix).filter(|stem| !stem.trim().is_empty())?;
            let mut pages = HashSet::new();
            for (word, word_pages) in &self.words {
                let matches = |text: &str| text.starts_with(prefix.as_str()) || text.starts_with(stemmed.as_str());
                if matches(word) || stem(word).is_some_and(|stem| matches(&stem)) {
                    pages.extend(word_pages.iter().copied());
                }
            }
            result = Some(match result {
                None => pages,
                Some(found) => found.intersection(&pages).copied().collect(),
            });
        }
        result
    }
}

/// `SearchUtil.HTML_PATTERN` replaced by spaces: `<…>` tags.
fn strip_html(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                result.push(' ');
            }
            _ if !in_tag => result.push(ch),
            _ => {}
        }
    }
    result
}

/// `PorterStemmerUtil.stem`: the Porter stem of a lowercase word; `None` for an empty word or one
/// with characters other than letters, digits, '-' and '_'. A prefix up to the last digit, '-' or
/// '_' stays as it is.
pub fn stem(word: &str) -> Option<String> {
    let chars: Vec<char> = word.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut last_non_letter = None;
    for (index, &ch) in chars.iter().enumerate() {
        if ch.is_numeric() || ch == '-' || ch == '_' {
            last_non_letter = Some(index);
        } else if !ch.is_alphabetic() {
            return None;
        }
    }
    let split = last_non_letter.map_or(0, |index| index + 1);
    if split > 0 && split < chars.len() {
        let head: String = chars[..split].iter().collect();
        return Some(head + &stem_string(&chars[split..]));
    }
    Some(stem_string(&chars))
}

fn stem_string(chars: &[char]) -> String {
    let mut word: Vec<char> = chars.to_vec();
    for step in [step1a, step1b, step1c, step2, step3, step4, step5a, step5b] {
        word = step(word);
    }
    word.into_iter().collect()
}

fn ends_with(word: &[char], suffix: &str) -> bool {
    let suffix: Vec<char> = suffix.chars().collect();
    word.len() >= suffix.len() && word[word.len() - suffix.len()..] == suffix[..]
}

fn without(word: &[char], count: usize) -> Vec<char> {
    word[..word.len() - count].to_vec()
}

fn with(mut word: Vec<char>, suffix: &str) -> Vec<char> {
    word.extend(suffix.chars());
    word
}

fn step1a(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "sses") || ends_with(&word, "ies") {
        without(&word, 2)
    } else if ends_with(&word, "ss") {
        word
    } else if ends_with(&word, "s") {
        without(&word, 1)
    } else {
        word
    }
}

fn step1b(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "eed") {
        if measure(&without(&word, 3)) > 0 { without(&word, 1) } else { word }
    } else if ends_with(&word, "ed") && contains_vowel(&without(&word, 2)) {
        step1b2(without(&word, 2))
    } else if ends_with(&word, "ing") && contains_vowel(&without(&word, 3)) {
        step1b2(without(&word, 3))
    } else {
        word
    }
}

fn step1b2(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "at") || ends_with(&word, "bl") || ends_with(&word, "iz") {
        with(word, "e")
    } else if ends_with_double_consonant(&word) && !(ends_with(&word, "l") || ends_with(&word, "s") || ends_with(&word, "z")) {
        without(&word, 1)
    } else if measure(&word) == 1 && ends_with_cvc(&word) {
        with(word, "e")
    } else {
        word
    }
}

fn step1c(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "y") && contains_vowel(&without(&word, 1)) {
        return with(without(&word, 1), "i");
    }
    word
}

/// A rule of steps 2 to 4: when the word ends with `suffix` and the measure of the word without
/// `cut` characters is above `min`, the word without `cut` characters plus `add`.
type Rule = (&'static str, usize, &'static str);

fn apply(word: Vec<char>, rules: &[Rule], min: usize) -> Vec<char> {
    for &(suffix, cut, add) in rules {
        // Each condition takes the suffix and the measure together, so a suffix whose measure
        // is too small lets the later rules try.
        if ends_with(&word, suffix) && measure(&without(&word, cut)) > min {
            return with(without(&word, cut), add);
        }
    }
    word
}

fn step2(word: Vec<char>) -> Vec<char> {
    const RULES: &[Rule] = &[
        ("ational", 5, "e"),
        ("tional", 2, ""),
        ("enci", 2, ""),
        ("anci", 1, "e"),
        ("izer", 1, ""),
        ("abli", 1, "e"),
        ("alli", 2, ""),
        ("entli", 2, ""),
        ("eli", 2, ""),
        ("ousli", 2, ""),
        ("ization", 5, "e"),
        ("ation", 3, "e"),
        ("ator", 2, "e"),
        ("alism", 3, ""),
        ("iveness", 4, ""),
        ("fulness", 4, ""),
        ("ousness", 4, ""),
        ("aliti", 3, ""),
        ("iviti", 3, "e"),
        ("biliti", 5, "le"),
    ];
    apply(word, RULES, 0)
}

fn step3(word: Vec<char>) -> Vec<char> {
    const RULES: &[Rule] =
        &[("icate", 3, ""), ("ative", 5, ""), ("alize", 3, ""), ("iciti", 3, ""), ("ical", 2, ""), ("ful", 3, ""), ("ness", 4, "")];
    apply(word, RULES, 0)
}

fn step4(word: Vec<char>) -> Vec<char> {
    const RULES: &[Rule] = &[
        ("al", 2, ""),
        ("ance", 4, ""),
        ("ence", 4, ""),
        ("er", 2, ""),
        ("ic", 2, ""),
        ("able", 4, ""),
        ("ible", 4, ""),
        ("ant", 3, ""),
        ("ement", 5, ""),
        ("ment", 4, ""),
        ("ent", 3, ""),
        ("sion", 3, ""),
        ("tion", 3, ""),
        ("ou", 2, ""),
        ("ism", 3, ""),
        ("ate", 3, ""),
        ("iti", 3, ""),
        ("ous", 3, ""),
        ("ive", 3, ""),
        ("ize", 3, ""),
    ];
    apply(word, RULES, 1)
}

fn step5a(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "e") {
        let stem = without(&word, 1);
        let m = measure(&stem);
        if m > 1 || (m == 1 && !ends_with_cvc(&stem)) {
            return stem;
        }
    }
    word
}

fn step5b(word: Vec<char>) -> Vec<char> {
    if ends_with(&word, "l") && measure(&without(&word, 1)) > 1 && ends_with_double_consonant(&word) {
        return without(&word, 1);
    }
    word
}

fn is_vowel(ch: char) -> bool {
    matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u')
}

/// Whether the word has a vowel, or else a 'y'.
fn contains_vowel(word: &[char]) -> bool {
    word.iter().any(|&ch| is_vowel(ch) || ch == 'y')
}

fn ends_with_double_consonant(word: &[char]) -> bool {
    let n = word.len();
    n > 1 && word[n - 1] == word[n - 2] && !contains_vowel(&word[n - 2..])
}

/// The number of vowel-consonant sequences in the word.
fn measure(word: &[char]) -> usize {
    let mut count = 0;
    let mut vowel_seen = false;
    for &ch in word {
        if is_vowel(ch) {
            vowel_seen = true;
        } else if vowel_seen {
            count += 1;
            vowel_seen = false;
        }
    }
    count
}

/// Whether the word ends consonant-vowel-consonant, the last not 'w', 'x' or 'y'.
fn ends_with_cvc(word: &[char]) -> bool {
    let n = word.len();
    if n < 3 {
        return false;
    }
    let (c2, v, c) = (word[n - 3], word[n - 2], word[n - 1]);
    !matches!(c, 'w' | 'x' | 'y') && !is_vowel(c) && is_vowel(v) && !is_vowel(c2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_as_porter() {
        for (word, expected) in [
            ("caresses", "caress"),
            ("ponies", "poni"),
            ("cats", "cat"),
            ("agreed", "agre"),
            ("hopping", "hop"),
            ("filing", "file"),
            ("happy", "happi"),
            ("relational", "relat"),
            ("scrolling", "scroll"),
            ("ligatures", "ligatur"),
            ("generalization", "gener"),
            ("controll", "control"),
        ] {
            assert_eq!(stem(word).as_deref(), Some(expected), "{word}");
        }
        assert_eq!(stem(""), None);
        assert_eq!(stem("a.b"), None);
        assert_eq!(stem("utf-8"), Some("utf-8".into()));
    }

    #[test]
    fn highlights_texts_sharing_a_stem() {
        assert!(is_highlighted("Enable ligatures", "ligature"));
        assert!(is_highlighted("Smooth scrolling", "scroll"));
        assert!(is_highlighted("Use smooth caret blinking", "smooth"));
        assert!(!is_highlighted("Use block caret", "smooth"));
        // Part of a word matches as a substring.
        assert!(is_highlighted("Show whitespaces", "whi"));
    }

    #[test]
    fn marks_what_a_filter_finds() {
        let marked =
            |text: &'static str, filter: &str| marked_ranges(text, filter).into_iter().map(|range| &text[range]).collect::<Vec<_>>();
        assert_eq!(marked("Cut/Copy/Paste Actions", "copy"), ["Copy"]);
        assert_eq!(marked("Copy Copyright", "copy"), ["Copy", "Copy"]);
        // A word with the stem of the filter's.
        assert_eq!(marked("Move Statement Up", "moved"), ["Move"]);
        assert!(marked("Paste", "copy").is_empty());
        assert!(is_component_highlighted("Save All", "save all", true));
        assert!(!is_component_highlighted("Save", "save file", true));
    }

    #[test]
    fn finds_pages_by_word_prefixes() {
        let mut index = SearchIndex::default();
        index.add("font", "Enable ligatures");
        index.add("font", "Line height:");
        index.add("appearance", "Smooth scrolling");
        index.add("caret", "Use smooth caret blinking");
        let found = |filter: &str| {
            let mut pages: Vec<&str> = index.pages(filter).unwrap_or_default().into_iter().collect();
            pages.sort();
            pages
        };
        assert_eq!(found("ligature"), ["font"]);
        assert_eq!(found("smooth"), ["appearance", "caret"]);
        assert_eq!(found("smooth scroll"), ["appearance"]);
        // Stop words are dropped from the filter.
        assert_eq!(found("the ligatures"), ["font"]);
        assert!(found("nothing").is_empty());
    }
}
