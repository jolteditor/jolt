// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/completion/actions/HippieWordCompletionHandler.java.

//! Cyclic Expand Word: what is typed becomes one word after the other of the text, and of the other open files, that starts so.

use std::collections::HashSet;

use super::carets::Change;
use super::completion::PrefixMatcher;
use super::*;
use crate::settings::CompletionSettings;

/// `HighlightManagerImpl.OCCURRENCE_LAYER`.
pub(super) const LAYER: i32 = 5999;

/// The texts of the other editors of the project.
pub type OtherTexts = Rc<dyn Fn(&App) -> Vec<Arc<Document>>>;

/// A word to expand to (`CompletionVariant`).
#[derive(Clone, Debug, PartialEq)]
struct Variant {
    /// The other editor it is in, else this one.
    other: Option<usize>,
    word: String,
    offset: usize,
}

/// What the next word follows on (`CompletionState`).
pub(super) struct Expansion {
    prefix: String,
    last: Variant,
    start: usize,
    text: ropey::Rope,
    carets: Vec<Position>,
}

/// Where the word expanded to comes from, until the next key.
pub(super) struct ExpandedFrom {
    pub range: Span,
    _keys: gpui::Subscription,
}

fn is_word_part(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$' | '-' | '*')
}

/// `processWords`: the words from `from` on, until `found` has enough. A token's end is a word's.
fn words(document: &Document, from: usize, mut found: impl FnMut(usize, &str) -> bool) {
    let mut word = String::new();
    let mut start = from;
    let mut is_named = false;
    let mut offset = from;
    let mut end = |start: usize, word: &mut String, is_named: &mut bool| {
        let goes_on = !std::mem::take(is_named) || found(start, word);
        word.clear();
        goes_on
    };
    let mut last = ' ';
    for character in document.rope().chars_at(from) {
        let is_part = is_word_part(character);
        // Only these two can be tokens of their own beside a word.
        let is_apart = |character: char| matches!(character, '-' | '*');
        let splits = !word.is_empty() && is_part && (is_apart(last) || is_apart(character)) && !document.is_within_token(offset);
        if (!is_part || splits) && !word.is_empty() && !end(start, &mut word, &mut is_named) {
            return;
        }
        if is_part {
            if word.is_empty() {
                start = offset;
            }
            word.push(character);
            is_named |= character.is_alphanumeric();
        }
        last = character;
        offset += 1;
    }
    if !word.is_empty() {
        end(start, &mut word, &mut is_named);
    }
}

/// `computeData`: where the word that ends at `offset` starts.
fn prefix_start(document: &Document, offset: usize) -> usize {
    let mut from = offset;
    let (line, column) = document.position_of(offset);
    let before = document.line_slice(line, 0, column);
    from -= before.chars().rev().take_while(|character| is_word_part(*character)).count();
    let mut start = offset;
    words(document, from, |at, word| {
        if at <= offset && at + word.chars().count() >= offset {
            start = at;
        }
        at + word.chars().count() < offset
    });
    start
}

/// `computeVariants`: the words that start like `matcher`'s prefix, each once, with those nearest to the caret kept.
fn variants(texts: &[(Option<usize>, &Document)], carets: &[usize], primary: usize, matcher: &PrefixMatcher) -> Vec<Variant> {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    let shortest = matcher.prefix.chars().count();
    for (other, document) in texts {
        words(document, 0, |start, word| {
            let end = start + word.chars().count();
            let is_prefix = other.is_none() && carets.iter().any(|caret| (start..=end).contains(caret));
            if !is_prefix && end - start > shortest && matcher.starts(word) {
                let variant = Variant { other: *other, word: word.to_owned(), offset: start };
                let caret = if other.is_none() { primary } else { 0 };
                if end > caret { after.push(variant) } else { before.push(variant) }
            }
            true
        });
    }
    let once = |variants: &mut Vec<Variant>, seen: &mut HashSet<String>| variants.retain(|variant| seen.insert(variant.word.clone()));
    before.reverse();
    let mut seen = HashSet::new();
    once(&mut before, &mut seen);
    before.reverse();
    // The words after the caret are counted anew.
    seen.clear();
    once(&mut after, &mut seen);
    before.extend(after);
    before
}

/// `computeNextVariant`, for the words of one of the two sources; none past the last.
fn next(variants: &[Variant], last: Option<&Variant>, start: usize, forward: bool, others: bool) -> Option<Variant> {
    let Some(last) = last else {
        return if others {
            if forward { variants.last() } else { variants.first() }
        } else if forward {
            variants.iter().rev().find(|variant| variant.offset < start).or(variants.first())
        } else {
            variants.iter().find(|variant| variant.offset > start).or(variants.first())
        }
        .cloned();
    };
    let same = |variant: &&Variant| {
        let side = last.offset > start && variant.offset > start || last.offset < start && variant.offset < start;
        variant.word == last.word && (side || others && variant.other == last.other)
    };
    // The last of those that are the same, as each takes the place of the one before.
    let place = variants.iter().rposition(|variant| same(&variant));
    match (place, forward) {
        (Some(place), true) => place.checked_sub(1).map(|place| variants[place].clone()),
        (Some(place), false) => variants.get(place + 1).cloned(),
        (None, true) => variants.last().cloned(),
        (None, false) => None,
    }
}

impl Editor {
    pub fn set_other_texts(&mut self, texts: OtherTexts) {
        self.other_texts = Some(texts);
    }

    pub(super) fn expand_word(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.viewer {
            return;
        }
        self.block_to_carets();
        self.close_completion(cx);
        let caret = self.caret_offset();
        let mut carets = self.carets();
        carets.sort_by_key(|caret| caret.caret);
        let places: Vec<_> = carets.iter().map(|caret| caret.caret).collect();
        let known = self.expanded.take().filter(|known| known.text.is_instance(self.document.rope()) && known.carets == places);
        let (prefix, last, start) = match known {
            Some(known) => (known.prefix, Some(known.last), known.start),
            None => {
                let start = prefix_start(&self.document, caret);
                (self.document.text(start, caret), None, start)
            }
        };
        let matcher = PrefixMatcher::new(prefix.clone(), CompletionSettings::get(cx).case);
        let offsets: Vec<_> = places.iter().map(|place| self.char_index(*place)).collect();
        let found = |others: bool, last: Option<&Variant>, cx: &App| {
            let variants = if others {
                let texts = self.other_texts.as_ref().map(|texts| texts(cx)).unwrap_or_default();
                let texts: Vec<_> = texts.iter().enumerate().map(|(index, text)| (Some(index), &**text)).collect();
                variants(&texts, &[], 0, &matcher)
            } else {
                variants(&[(None, &self.document)], &offsets, caret, &matcher)
            };
            next(&variants, last, start, forward, others)
        };
        // Past the last word of this text come those of the others, and back.
        let others = last.as_ref().is_some_and(|last| last.other.is_some());
        let variant = found(others, last.as_ref(), cx).or_else(|| found(!others, None, cx));

        let text = variant.as_ref().map_or(&prefix, |variant| &variant.word).clone();
        let typed = caret - start;
        let length = text.chars().count();
        let change = |(own, at): (&CaretState, &usize)| {
            // What is selected after the caret stays so.
            let selected = self.char_index(own.selection().1).checked_sub(*at).filter(|selected| *selected > 0);
            let range = at.saturating_sub(typed)..*at;
            Change {
                range,
                text: text.clone(),
                caret: Some(length),
                selects: selected.map(|selected| (length as isize, (length + selected) as isize)),
            }
        };
        let changes: Vec<_> = carets.iter().zip(&offsets).map(change).collect();
        let primary = offsets.iter().position(|offset| *offset == caret).unwrap_or(0);
        let added = |before: usize| {
            changes.iter().filter(|change| change.range.end <= before).count() as isize * (length as isize - typed as isize)
        };
        let shifted = |offset: usize| offset.saturating_add_signed(added(offset));
        let moved = variant
            .map(|variant| Variant { offset: if variant.other.is_some() { variant.offset } else { shifted(variant.offset) }, ..variant });
        self.anchor = None;
        self.replace_at_carets(changes, false, cx);
        let carets = self.carets();
        self.put_carets(carets.clone(), primary.min(carets.len() - 1));
        let Some(variant) = moved else { return };
        if variant.other.is_none() {
            let this = cx.weak_entity();
            let keys = cx.intercept_keystrokes(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    this.expanded_from = None;
                    this.update_stripe_marks(cx);
                    cx.notify();
                })
                .ok();
            });
            let range = (self.position_of(variant.offset), self.position_of(variant.offset + length));
            self.expanded_from = Some(ExpandedFrom { range, _keys: keys });
            self.update_stripe_marks(cx);
        }
        let mut carets: Vec<_> = self.carets().into_iter().map(|caret| caret.caret).collect();
        carets.sort();
        let start = self.caret_offset().saturating_sub(length);
        self.expanded = Some(Expansion { prefix, last: variant, start, text: self.document.rope().clone(), carets });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_ui::name_matcher::MatchingMode;

    fn cycle(text: &str, others: &[&str], forward: bool, times: usize) -> Vec<String> {
        let at = text.chars().position(|c| c == '|').unwrap();
        let document = Document::from_text(&text.replace('|', ""));
        let others: Vec<_> = others.iter().map(|text| Document::from_text(text)).collect();
        let start = prefix_start(&document, at);
        let matcher = PrefixMatcher::new(document.text(start, at), MatchingMode::FirstLetter);
        let own = variants(&[(None, &document)], &[at], at, &matcher);
        let texts: Vec<_> = others.iter().enumerate().map(|(index, text)| (Some(index), text)).collect();
        let theirs = variants(&texts, &[], 0, &matcher);
        let mut last: Option<Variant> = None;
        let mut is_theirs = false;
        (0..times)
            .map(|_| {
                let of = |theirs_now: bool| if theirs_now { &theirs[..] } else { &own[..] };
                last = next(of(is_theirs), last.as_ref(), start, forward, is_theirs).or_else(|| {
                    is_theirs = !is_theirs;
                    next(of(is_theirs), None, start, forward, is_theirs)
                });
                last.as_ref().map_or(String::new(), |last| last.word.clone())
            })
            .collect()
    }

    #[test]
    fn goes_through_the_words() {
        let text = "foo_a foo_b foo_a foobar f| foo_c foo_a";
        assert_eq!(cycle(text, &[], true, 6), ["foobar", "foo_a", "foo_b", "", "foobar", "foo_a"]);
        assert_eq!(cycle(text, &[], false, 3), ["foo_c", "foo_a", ""]);
        assert_eq!(cycle("fo|", &["foo x", "xfo fob"], true, 3), ["fob", "foo", ""]);
        assert_eq!(cycle("a-b-c a*d a|", &[], true, 3), ["a*d", "a-b-c", ""]);
    }
}
