// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownIndentPastePreProcessor.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownLinkEditingUtil.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownLinkPastePreProcessor.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListCopyPastePostProcessor.kt

//! Pasting into Markdown, and where the lines of its text start.

use std::ops::Range;

use super::markdown::{Row, prefix};
use super::{Changed, Code, Edit, is_blank};
use crate::Document;
use crate::markdown_blocks::{Blocks, Container, Leaf};

/// The blanks that belong before lines of text, where they change: as many as the text of its item has, or none. Code, HTML, quotes
/// and the lines that items start on stay as they are.
pub(crate) fn text_indents(document: &Document, lines: Range<usize>) -> Vec<(Range<usize>, String)> {
    let blocks = Blocks::around(document, lines.clone());
    let indent = |number: usize| {
        let line = blocks.line(number)?;
        if line.leaf != Leaf::Text || line.containers.contains(&Container::Quote) {
            return None;
        }
        let Some(item) = line.item else { return Some(String::new()) };
        let first = blocks.items[item].first;
        let containers = &blocks.line(first)?.containers;
        // The item may start others on its line.
        let depth = blocks.around_item(item).count();
        let own = containers.iter().enumerate().filter(|(_, container)| matches!(container, Container::Item(_))).nth(depth - 1)?.0;
        let own = &containers[..=own];
        (first != number && !own.contains(&Container::Quote)).then(|| prefix(own))
    };
    let change = |number: usize| {
        let row = Row::of(document, number);
        let had: String = row.text.iter().take_while(|c| is_blank(**c)).collect();
        let indent = indent(number).filter(|indent| *indent != had)?;
        Some((row.start..row.start + had.chars().count(), indent))
    };
    lines.filter_map(change).collect()
}

/// `getLinkDestination`. IntelliJ takes any text with a colon for an address, such as `std::vec`.
pub(crate) fn address(text: &str) -> Option<&str> {
    let text = text.trim();
    let (scheme, rest) = text.split_once(':')?;
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let is_address = rest.strip_prefix("//").is_some_and(|rest| !rest.is_empty()) || scheme == "mailto" && rest.contains('@');
    (is_scheme && is_address && !text.contains(char::is_whitespace)).then_some(text)
}

/// `containsIndentedListItem` and `containsFootnoteContinuation`: text that comes with its own indentation.
fn is_indented(text: &str) -> bool {
    let starts_item = |line: &str| {
        let sign = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let number = line.len() - sign.len();
        let after = if number == 0 { sign.strip_prefix(['-', '*', '+']) } else { sign.strip_prefix(['.', ')']) };
        number < 10 && after.is_some_and(|after| after.is_empty() || after.starts_with(is_blank))
    };
    let mut in_footnote = false;
    text.lines().any(|line| {
        let rest = line.trim_start_matches(is_blank);
        let is_in = rest.len() < line.len() && !rest.is_empty();
        let goes_on = is_in && (in_footnote || starts_item(rest));
        in_footnote |= rest.strip_prefix("[^").and_then(|rest| rest.split_once("]:")).is_some_and(|(name, _)| !name.contains([' ', ']']));
        goes_on
    })
}

impl Code<'_> {
    pub(crate) fn pasted_in_markdown(&self, selection: &Range<usize>, text: &str) -> Edit {
        let document = self.document;
        let plain = |text: String| {
            let caret = text.chars().count();
            Edit::new(selection.clone(), text, caret)
        };
        let row = Row::at(document, selection.start);
        let last = document.position_of(selection.end).0;
        let blocks = Blocks::around(document, row.number..last + 1);
        let Some(line) = blocks.line(row.number) else { return plain(text.to_owned()) };
        let selected = document.text(selection.start, selection.end);
        if let Some(address) = address(text).filter(|_| !selected.trim().is_empty() && self::address(&selected).is_none()) {
            let is_text = |line: usize| blocks.line(line).is_some_and(|line| matches!(line.leaf, Leaf::Text | Leaf::Blank));
            let is_link = is_text(row.number) && is_text(last) && !self.is_in_link_or_code(selection);
            return plain(if is_link { format!("[{selected}]({address})") } else { text.to_owned() });
        }
        let is_quoted = line.containers.last() == Some(&Container::Quote);
        if !text.contains('\n') || line.leaf == Leaf::Other {
            return plain(text.to_owned());
        }
        if line.leaf == Leaf::Fence || is_quoted {
            let indent = prefix(&line.containers);
            // `MarkdownCodeFenceUtils.getIndent`: the markers of items count as blanks.
            let before = row.text[..selection.start - row.start].iter();
            let before: String = before.map(|c| if matches!(c, '>' | '\t') { *c } else { ' ' }).collect();
            let signs = indent.trim_end();
            if indent.is_empty() || !before.starts_with(&indent) {
                return plain(text.to_owned());
            }
            let has_signs = |line: &str| !signs.is_empty() && line.starts_with(signs);
            let lines = text.split('\n').enumerate();
            let lines = lines.map(|(at, line)| if at == 0 || has_signs(line) { line.to_owned() } else { format!("{indent}{line}") });
            return plain(lines.collect::<Vec<_>>().join("\n"));
        }
        if is_indented(text) {
            return plain(text.to_owned());
        }
        let mut changed = Changed::new(document);
        changed.replace(selection.clone(), text);
        let mut caret = selection.start + text.chars().count();
        let starts_line = row.text[..selection.start - row.start].iter().all(|c| is_blank(*c));
        let end = changed.document.position_of(caret);
        // What follows the last line break isn't pasted.
        let lines = row.number + usize::from(!starts_line)..end.0 + usize::from(end.1 > 0);
        for (range, indent) in text_indents(&changed.document, lines).into_iter().rev() {
            caret = caret + indent.chars().count() - range.len();
            changed.replace(range, &indent);
        }
        changed.edit(document, caret)
    }

    /// `isInIgnoredContext`: whether a selection starts or ends in a link, a picture, code or a tag.
    fn is_in_link_or_code(&self, selection: &Range<usize>) -> bool {
        self.document.parse(None);
        let rope = self.document.rope();
        let is_in = |at: usize| self.document.syntax().is_some_and(|syntax| syntax.is_in_link_or_code(rope, rope.char_to_byte(at)));
        is_in(selection.start) || is_in(selection.end - 1)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Document, SmartKeysSettings, pasting};

    /// Pastes over `|`, or over what is between two.
    fn pasted(before: &str, text: &str) -> String {
        let marks: Vec<_> = before.chars().enumerate().filter(|(_, c)| *c == '|').map(|(at, _)| at).collect();
        let selection = marks[0]..marks[marks.len() - 1] - (marks.len() - 1);
        let mut document = Document::from_text(&before.replace('|', ""));
        document.set_language(jolt_util::machine_path::MachinePath::new("a.md"));
        document.parse(None);
        let edit = pasting::paste(&document, selection, text, None, SmartKeysSettings::default());
        document.replace(edit.range.start, edit.range.end, &edit.text);
        let caret = edit.range.start + edit.caret;
        document.replace(caret, caret, "|");
        document.contents()
    }

    /// `MarkdownIndentPastePreProcessorTest`
    #[test]
    fn lines_go_to_their_block() {
        let footnote = "[^note]:\n\tFootnote text";
        assert_eq!(pasted("|", footnote), format!("{footnote}|"));
        assert_eq!(pasted("- |", "first\n second"), "- first\n  second|");
        let lines = "a multiline\nstring to paste\nwithin list";
        assert_eq!(
            pasted("* item\n  * > |\n  * item 2", lines),
            "* item\n  * > a multiline\n    > string to paste\n    > within list|\n  * item 2"
        );
        assert_eq!(pasted("> quote\n> |", "a\nb"), "> quote\n> a\n> b|");
        assert_eq!(pasted("> > |", "a\nb"), "> > a\n> > b|");
        assert_eq!(pasted("> quote\n> |", "a\n> b"), "> quote\n> a\n> b|");
        assert_eq!(
            pasted("* item\n  * ```\n    |\n    ```", lines),
            "* item\n  * ```\n    a multiline\n    string to paste\n    within list|\n    ```"
        );
        assert_eq!(pasted("> ```\n> |\n> ```", "a\nb"), "> ```\n> a\n> b|\n> ```");
        assert_eq!(pasted("```\n|\n```", "a\n  b"), "```\na\n  b|\n```");
        assert_eq!(pasted("* item\n  * ```\n|    x\n    ```", "    a\n    b\n"), "* item\n  * ```\n    a\n    b\n|    x\n    ```");
    }

    #[test]
    fn lists_and_code_keep_their_indentation() {
        assert_eq!(pasted("- x\n|", "- a\n  - b\n"), "- x\n- a\n  - b\n|");
        assert_eq!(pasted("|", "    code\n    more"), "    code\n    more|");
        assert_eq!(pasted("x\n\n|\n\ny", "  a\n  b\n"), "x\n\na\nb\n|\n\ny");
        assert_eq!(pasted("- |", "a\n- b\nc"), "- a\n- b\n  c|");
        assert_eq!(pasted("- a |c", "b\n"), "- a b\n|c");
        assert_eq!(pasted("a |c", "std::vec"), "a std::vec|c");
    }

    /// `MarkdownLinkPastePreProcessorTest`
    #[test]
    fn an_address_makes_a_link_of_the_selection() {
        let link = |before: &str| pasted(before, "https://example.com");
        assert_eq!(link("Some |text| here"), "Some [text](https://example.com)| here");
        assert_eq!(link("- |item|"), "- [item](https://example.com)|");
        let stays = [
            "```\n|some code|\n```",
            "    |some code|",
            "`|some code|`",
            "[|link text|](https://old.example.com)",
            "|[link](https://old.example.com)|",
            "|[link][label]|\n\n[label]: https://old.example.com",
            "|[label]|\n\n[label]: https://old.example.com",
            "[link](|https://old.example.com|)",
            "|https://old.example.com|",
            "<|https://old.example.com|>",
            "<div>\n|some text|\n</div>",
            "---\ntitle: |some text|\n---",
            "Some |   | text",
        ];
        for before in stays {
            let parts: Vec<_> = before.split('|').collect();
            assert_eq!(link(before), format!("{}https://example.com|{}", parts[0], parts[2]), "{before}");
        }
        assert_eq!(pasted("a |b| c", "std::vec"), "a std::vec| c");
    }
}
