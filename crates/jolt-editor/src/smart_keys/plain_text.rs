// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedQuoteImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/BackspaceHandler.java
// - platform/lang-impl/src/com/intellij/ide/highlighter/custom/impl/CustomFileTypeQuoteHandler.java
// - platform/lang-impl/src/com/intellij/openapi/fileTypes/PlainTextSyntaxHighlighterFactory.java

//! Quotes in plain text. Its lexer knows white space and brackets, and takes each run of other characters for a literal.

use std::ops::Range;

use super::{Code, Edit, REACH, closer, is_pair_to_delete, is_quote};

impl Code<'_> {
    /// Whether a character belongs to a run (`CustomHighlighterTokenType.CHARACTER`).
    fn is_in_run(&self, at: usize) -> bool {
        self.at(at).is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'))
    }

    fn starts_run(&self, at: usize) -> bool {
        at == 0 || !self.is_in_run(at - 1)
    }

    /// `isClosingQuote`: the last character of a run.
    fn ends_run(&self, at: usize) -> bool {
        self.is_in_run(at) && !self.is_in_run(at + 1)
    }

    /// `handleQuote`.
    pub(super) fn quote_in_plain_text(&self, selection: Range<usize>, character: char) -> Option<Edit> {
        let caret = selection.start;
        if !self.settings.pair_quotes || !is_quote(character) {
            return None;
        }
        // `isTypingEscapeQuote`.
        if (0..caret).rev().take_while(|at| self.at(*at) == Some('\\')).count() % 2 != 0 {
            return None;
        }
        if selection.is_empty() && self.at(caret) == Some(character) && self.ends_run(caret) {
            return Some(Edit::new(caret..caret, String::new(), 1));
        }
        let next = self.at(selection.end);
        if !self.starts_run(caret) || next.is_some_and(|next| next.is_alphanumeric() || next == '_') {
            return None;
        }
        // `hasNonClosedLiteral`: a run in the rest of the line, the one with this quote first, that doesn't end with a quote.
        let line_end = self.line_end_offset(selection.end);
        let mut run = (1, character);
        let mut is_open = false;
        for at in selection.end..=line_end {
            match self.at(at).filter(|_| at < line_end && self.is_in_run(at)) {
                Some(c) => run = (run.0 + 1, c),
                None if run.0 > 0 => {
                    is_open |= run.0 == 1 || !matches!(run.1, '"' | '\'');
                    run.0 = 0;
                }
                None => {}
            }
        }
        if !is_open {
            return None;
        }
        let mut edit = Edit::new(selection, format!("{character}{character}"), 1);
        edit.closes = true;
        Some(edit)
    }

    /// `BackspaceHandler`: an empty pair goes as one, though only quotes are typed as one.
    pub(super) fn backspace_in_plain_text(&self, caret: usize) -> Option<Edit> {
        let before = self.before(caret)?;
        let goes = if let Some(closing) = closer(before) {
            let is_empty = self.settings.pair_brackets && self.at(caret) == Some(closing);
            is_empty && is_pair_to_delete(self.all_brackets(caret), caret, closing)
        } else {
            is_quote(before) && self.settings.pair_quotes && self.at(caret) == Some(before) && self.starts_run(caret - 1)
        };
        goes.then(|| Edit::new(caret - 1..caret + 1, String::new(), 0))
    }

    fn all_brackets(&self, caret: usize) -> Vec<(usize, char)> {
        let start = caret.saturating_sub(REACH);
        let characters = self.document.rope().chars_at(start).take(caret + REACH - start).enumerate();
        characters.filter(|(_, c)| matches!(c, '(' | ')' | '[' | ']' | '{' | '}')).map(|(at, c)| (start + at, c)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{backspace, enter, typed};

    #[test]
    fn enter_goes_past_blanks_before_a_text() {
        let enter = |text| enter("notes.txt", text);
        assert_eq!(enter("  ab|  cd"), "  ab\n    |cd");
        assert_eq!(enter("ab|\tcd"), "ab\n\t|cd");
        assert_eq!(enter("  |  cd"), "  \n  |  cd");
        assert_eq!(enter("  ab|  \nx"), "  ab\n  |  \nx");
        assert_eq!(enter("ab|  "), "ab\n|  ");
    }

    #[test]
    fn quotes_come_in_pairs_in_plain_text() {
        let typed = |text, character| typed("notes.txt", text, character);
        assert_eq!(typed("a |", '"'), "a \"|\"");
        assert_eq!(typed("|\nb", '\''), "'|'\nb");
        assert_eq!(typed("(|)", '`'), "(`|`)");
        assert_eq!(typed("a \"|\"", '"'), "a \"\"|");
        assert_eq!(typed("\"abc|\" d", '"'), "\"abc\"| d");
        for (text, character) in [("a|", '"'), ("|a", '"'), ("don|t", '\''), ("\\|", '"'), ("|\"x\"", '"'), ("a |", '(')] {
            assert_eq!(typed(text, character), "-", "{text}");
        }
        assert_eq!(typed("|.", '"'), "\"|\".");
        let backspace = |text| backspace("notes.txt", text);
        assert_eq!(backspace("a \"|\""), "a |");
        assert_eq!(backspace("(|)"), "|");
        assert_eq!(backspace("((|))"), "(|)");
        assert_eq!(backspace("((|)"), "-");
        assert_eq!(backspace("a \"|\"x"), "a |x");
        assert_eq!(backspace("a|b"), "-");
    }
}
