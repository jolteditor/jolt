// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/completion/WordCompletionContributor.java
// - platform/lang-api/src/com/intellij/lang/DefaultWordCompletionFilter.java
// - platform/indexing-impl/src/com/intellij/psi/impl/cache/impl/id/IdTableBuilding.java (scanWords)
// - plugins/textmate/backend/src/org/jetbrains/plugins/textmate/editor/TextMateCompletionContributor.java

//! The words of the text as suggestions: in plain text and comments, and in code that no server knows.

use std::collections::HashSet;

use jolt_syntax::Literal;

use super::completion::CompletionItem;
use super::*;

/// `scanWords`' limit.
const LONGEST: usize = 100;

/// Which words to suggest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Words {
    None,
    /// Once part of one is typed.
    Typed,
    All,
}

impl Editor {
    /// `shouldPerformWordCompletion`; `asked` tells that a server was.
    pub(super) fn words_to_suggest(&self, asked: bool, explicit: bool) -> Words {
        if self.document.syntax().is_none() {
            return if explicit { Words::Typed } else { Words::None };
        }
        if !asked {
            // Typing asks for these only by a part of one, not by the dot after a value.
            return if explicit { Words::All } else { Words::Typed };
        }
        let caret = self.caret_offset();
        let before = caret.saturating_sub(1);
        let holds = |(range, literal): &(std::ops::Range<usize>, Literal)| *literal == Literal::Comment && range.contains(&before);
        if explicit && self.document.literals(before..caret).iter().any(holds) { Words::Typed } else { Words::None }
    }
}

fn is_word_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// `addWordCompletionVariants`: each word of the text but the one at the caret, in the text's order. What is typed goes on to be
/// an identifier, or a word of letters and digits: how long that is comes with each.
pub(super) fn suggestions(text: &ropey::Rope, caret: usize, wanted: Words) -> Vec<(String, usize)> {
    let before = |is_part: fn(char) -> bool| text.chars_at(caret).reversed().take_while(|character| is_part(*character)).count();
    let digits = |typed: usize| text.chars_at(caret - typed).take(typed).take_while(char::is_ascii_digit).count();
    let identifier = before(is_word_part);
    let identifier = identifier - digits(identifier);
    let plain = before(char::is_alphanumeric);
    if wanted == Words::None || wanted == Words::Typed && identifier == 0 {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut offset = 0;
    for character in text.chars().chain(['\n']) {
        // What is after the caret counts as a word of its own.
        if !is_word_part(character) || offset == caret {
            let length = word.chars().count();
            if length > 0 && length <= LONGEST && offset != caret && seen.insert(word.clone()) {
                words.push(word.clone());
            }
            word.clear();
        }
        if is_word_part(character) {
            word.push(character);
        }
        offset += 1;
    }
    let mut found: Vec<_> = words.iter().map(|word| (word.clone(), identifier)).collect();
    if plain != identifier {
        found.extend(words.into_iter().map(|word| (word, plain)));
    }
    found
}

/// `createWordSuggestion`.
pub(super) fn item((word, before): (String, usize)) -> CompletionItem {
    let text = SharedString::from(word);
    CompletionItem {
        text: text.clone(),
        tail: "".into(),
        type_text: "".into(),
        icon: Some(jolt_ui::icons::nodes::WORD.into()),
        bold: false,
        strikeout: false,
        match_text: text.clone(),
        sort_text: None,
        before: Some(before),
        after: (0, 0),
        insert: text,
        is_snippet: false,
        is_callable: false,
        is_word: true,
        template: None,
        postfix: None,
        command: None,
        details: Rc::new(|_| None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str, wanted: Words) -> Vec<String> {
        let caret = text.chars().position(|character| character == '|').unwrap();
        let items = suggestions(&ropey::Rope::from_str(&text.replace('|', "")), caret, wanted);
        items.iter().map(|item| format!("{} {}", item.0, item.1)).collect()
    }

    #[test]
    fn words_of_the_text() {
        assert_eq!(words("one two-three one\ntw| é_1", Words::Typed), ["one 2", "two 2", "three 2", "é_1 2"]);
        assert_eq!(words("one two |", Words::Typed), [""; 0]);
        assert_eq!(words("one two |", Words::All), ["one 0", "two 0"]);
        assert_eq!(words("one a_b|c", Words::Typed), ["one 3", "c 3", "one 1", "c 1"]);
        assert_eq!(words(&format!("{} b|", "a".repeat(101)), Words::Typed), [""; 0]);
    }
}
