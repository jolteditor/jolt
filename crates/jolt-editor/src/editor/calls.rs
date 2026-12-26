// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-api/src/com/intellij/codeInsight/completion/util/ParenthesesInsertHandler.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/completion/JavaFrontendCompletionUtil.kt (insertParentheses)

//! What a suggestion that calls something puts into the text: a server says it with the parentheses and a place for each
//! argument, and the settings and what is typed to choose it tell how much of that goes in.

use crate::settings::CompletionSettings;

/// A suggestion's text such as `name(${1:first}, ${2:second});$0`.
struct Call<'a> {
    name: &'a str,
    arguments: &'a str,
    semicolon: &'a str,
}

/// What goes into the text instead of a call as the server says it.
#[derive(Debug, PartialEq)]
pub(super) struct Inserted {
    pub text: String,
    /// Where the caret goes, from the text's start.
    pub caret: usize,
    /// The character typed to choose it is a part of it (`setAddCompletionChar`).
    pub takes_character: bool,
    /// The caret is before a parenthesis that Tab goes past.
    pub closes: bool,
}

impl<'a> Call<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let text = text.strip_suffix("$0").or_else(|| text.strip_suffix("${0}")).unwrap_or(text);
        let (text, semicolon) = text.strip_suffix(';').map_or((text, ""), |text| (text, ";"));
        let (name, arguments) = text.strip_suffix(')')?.split_once('(')?;
        // Not a macro, nor one with other places to fill in.
        if name.is_empty() || name.contains(|character: char| character.is_whitespace() || "!${}\\\"'".contains(character)) {
            return None;
        }
        // Not several calls.
        let mut open = 0usize;
        for character in arguments.chars() {
            match character {
                '(' => open += 1,
                ')' => open = open.checked_sub(1)?,
                _ => {}
            }
        }
        Some(Self { name, arguments, semicolon })
    }

    /// Servers say only the name where parentheses follow it.
    fn before_parentheses(name: &'a str, rest: &str) -> Option<Self> {
        let is_name = name.chars().all(|character| character.is_alphanumeric() || "_:.".contains(character));
        (is_name && !name.is_empty() && rest.starts_with('(')).then_some(Self { name, arguments: "$0", semicolon: "" })
    }
}

/// Whether what the list shows after a name (`(…)`), or the type at its right (`def name() -> int`), says that it is called with
/// nothing: some servers have a place between the parentheses all the same.
pub(super) fn takes_nothing(tail: &str, type_text: &str) -> bool {
    let is_empty = |text: &str| text.split_once('(').is_some_and(|(_, parameters)| parameters.starts_with(')'));
    tail.trim_start().starts_with("()") || is_empty(type_text)
}

/// What to insert for a call that the server says as `text`, with `character` typed to choose it (a tab for Tab). `rest` is
/// what follows it in the text. None if it goes in as it is.
pub(super) fn inserted(
    text: &str,
    takes_nothing: bool,
    rest: &str,
    character: Option<char>,
    settings: &CompletionSettings,
) -> Option<Inserted> {
    let call = Call::parse(text).or_else(|| Call::before_parentheses(text, rest))?;
    let opens = character == Some('(');
    // `hasTail`: nothing is to be said between the parentheses.
    let has_tail = character.is_some_and(|character| !['(', '\t'].contains(&character));
    let has_parameters = call.arguments.contains('$') && !has_tail && !takes_nothing;
    let name = call.name.chars().count();
    let ends = |text: String| Inserted { caret: text.chars().count(), text, takes_character: false, closes: false };
    // `findExistingLeftParenthesis`: on the same line.
    let gap = rest.chars().take_while(|character| [' ', '\t'].contains(character)).count();
    let mut after = rest.chars().skip(gap);
    if (settings.parentheses || opens) && after.next() == Some('(') {
        let caret = match after.next() {
            _ if opens || has_parameters => name + gap + 1,
            Some(')') => name + gap + 2,
            _ => name,
        };
        return Some(Inserted { text: call.name.to_owned(), caret, takes_character: opens, closes: false });
    }
    if !settings.parentheses && !opens {
        return Some(ends(call.name.to_owned()));
    }
    if has_tail {
        return Some(ends(format!("{}()", call.name)));
    }
    let text = || format!("{}(){}", call.name, call.semicolon);
    if opens || has_parameters && !settings.parameter_names {
        return Some(Inserted { text: text(), caret: name + 1, takes_character: opens, closes: true });
    }
    (takes_nothing && !call.arguments.is_empty()).then(|| ends(text()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(text: &str, rest: &str, character: Option<char>, settings: &CompletionSettings) -> (String, bool) {
        let Some(inserted) = inserted(text, false, rest, character, settings) else { return (text.to_owned(), false) };
        let whole: Vec<char> = inserted.text.chars().chain(rest.chars()).collect();
        let (before, after) = whole.split_at(inserted.caret);
        (before.iter().chain(&['|']).chain(after).collect(), inserted.takes_character)
    }

    #[test]
    fn parentheses_with_the_caret() {
        let set = CompletionSettings::default();
        let text = |text, character| after(text, "", character, &set).0;
        assert_eq!(text("len()$0", None), "len()$0");
        assert_eq!(text("push(${1:value});$0", None), "push(|);");
        assert_eq!(text("a::new(${1:(a, b)}, $2)$0", None), "a::new(|)");
        assert_eq!(text("push(${1:value});$0", Some('.')), "push()|");
        assert_eq!(text("len()", Some(';')), "len()|");
        assert_eq!(after("push(${1:value});$0", "", Some('('), &set), ("push(|);".into(), true));
        assert_eq!(after("len()", "", Some('('), &set), ("len(|)".into(), true));
        // Not calls.
        for other in ["value", "println!(\"$0\")", "if ($1) $0", "a($1).b($2)", "from<$1>($2)", "($1)"] {
            assert_eq!(text(other, None), other);
        }
    }

    #[test]
    fn settings_of_calls() {
        let named = CompletionSettings { parameter_names: true, ..Default::default() };
        assert_eq!(after("push(${1:value})$0", "", None, &named).0, "push(${1:value})$0");
        assert_eq!(after("push(${1:value})$0", "", Some(','), &named).0, "push()|");
        let bare = CompletionSettings { parentheses: false, ..Default::default() };
        assert_eq!(after("push(${1:value});$0", "", None, &bare).0, "push|");
        assert_eq!(after("push(${1:value})$0", "", Some('.'), &bare).0, "push|");
        assert_eq!(after("push(${1:value})$0", "", Some('('), &bare), ("push(|)".into(), true));
    }

    #[test]
    fn calls_with_nothing() {
        assert!(takes_nothing("()", "") && takes_nothing("", "def lonely() -> int") && takes_nothing("", "func() int"));
        assert!(!takes_nothing("(…)", "fn(i32)") && !takes_nothing("(import os)", "") && !takes_nothing("", "int"));
        assert!(!takes_nothing("", "def takes(call: () -> int)"));
        let set = CompletionSettings::default();
        let text = |character| inserted("lonely($0)", true, "", character, &set).map(|inserted| (inserted.text, inserted.caret));
        assert_eq!((text(None), text(Some('('))), (Some(("lonely()".into(), 8)), Some(("lonely()".into(), 7))));
    }

    #[test]
    fn parentheses_that_are_there() {
        let set = CompletionSettings::default();
        let text = |text, rest, character| after(text, rest, character, &set).0;
        assert_eq!(text("push(${1:value})$0", "(1)", Some('\t')), "push(|1)");
        assert_eq!(text("len()", " ();", None), "len ()|;");
        assert_eq!(text("len()", "(1)", None), "len|(1)");
        assert_eq!(text("len()", "\n(1)", None), "len()");
        assert_eq!(text("push(${1:value})$0", "()", Some('.')), "push()|");
        assert_eq!(text("push(${1:value})$0", "(1)", Some('.')), "push|(1)");
        // Only the name, as servers say it then.
        assert_eq!(text("push", "(1)", None), "push(|1)");
        assert_eq!(text("push", " (1)", None), "push");
        let caret = |takes_nothing| inserted("len", takes_nothing, "()", None, &set).map(|inserted| inserted.caret);
        assert_eq!((caret(true), caret(false)), (Some(5), Some(4)));
    }
}
