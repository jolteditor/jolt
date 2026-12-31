// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/JoinLinesHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/CommentJoinLinesHandler.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownJoinQuoteLinesHandler.kt

//! Joins lines: comments with comments, and code with a space where one belongs.

use std::ops::Range;

use jolt_syntax::Literal;

use crate::Document;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Joined {
    /// Replacements in order, at offsets in the text before them.
    pub edits: Vec<(Range<usize>, String)>,
    /// Where the caret goes without a selection, in the changed text.
    pub caret: Option<usize>,
}

struct Joiner<'a> {
    doc: &'a Document,
    literals: Vec<(Range<usize>, Literal)>,
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    edits: Vec<(Range<usize>, String)>,
    /// Where in the text before, and how far into what is inserted there.
    caret: Option<(usize, usize)>,
    /// Where the line comments joined so far start.
    run: Option<usize>,
}

/// Joins the lines `first..=last`; a comment stays within `margin` columns when only two are.
pub(crate) fn join(doc: &Document, first: usize, last: usize, margin: usize) -> Joined {
    let typing = doc.syntax().map(|syntax| syntax.language().typing());
    let mut joiner = Joiner {
        doc,
        literals: doc.literals(doc.char_index(first, 0)..doc.char_index(last, doc.line_len(last))),
        line_comments: typing.map_or(&[], |typing| typing.line_comments),
        block_comment: typing.and_then(|typing| typing.block_comment),
        edits: Vec::new(),
        caret: None,
        run: None,
    };
    // The text of the lines so far ends there, if they have any.
    let mut end = joiner.text(first).map(|text| text.end);
    let blank_start = doc.char_index(first, 0);
    for line in first + 1..=last {
        let text = joiner.text(line);
        match (end, text) {
            (Some(left), Some(text)) => {
                if first + 1 == last && joiner.fill_comment(left, &text, margin) {
                    break;
                }
                if !joiner.join_quoted(left, line) {
                    joiner.join_at(left, text.start);
                }
                end = Some(text.end);
            }
            (None, Some(text)) => {
                // `adjustLineIndent` gives a language's lines their indentation back.
                let start = if doc.syntax().is_some() { doc.char_index(line, 0) } else { text.start };
                joiner.edits.push((blank_start..start, String::new()));
                joiner.caret = Some((text.start, 0));
                end = Some(text.end);
            }
            (Some(left), None) if line == last => {
                joiner.edits.push((left..doc.char_index(line, doc.line_len(line)), String::new()));
                joiner.caret.get_or_insert((left, 0));
            }
            (None, None) if line == last => {
                joiner.edits.push((blank_start..doc.char_index(line, doc.line_len(line)), String::new()));
                joiner.caret = Some((blank_start, 0));
            }
            _ => {}
        }
    }
    joiner.edits.sort_by_key(|(range, _)| (range.start, range.end));
    let shift = |(at, into): (usize, usize)| {
        let before = joiner.edits.iter().filter(|(range, _)| range.end <= at && range.start < at);
        before.fold(at + into, |at, (range, text)| at + text.chars().count() - range.len())
    };
    Joined { caret: joiner.caret.map(shift), edits: joiner.edits }
}

impl Joiner<'_> {
    /// Where a line's text is, without the blanks around it.
    fn text(&self, line: usize) -> Option<Range<usize>> {
        let start = self.doc.char_index(line, 0);
        let text = self.doc.line(line);
        let blank = |c: &char| matches!(c, ' ' | '\t');
        let indent = text.chars().take_while(blank).count();
        let length = text.chars().count();
        (indent < length).then(|| start + indent..start + length - text.chars().rev().take_while(blank).count())
    }

    fn at(&self, offset: usize) -> Option<char> {
        self.doc.rope().get_char(offset)
    }

    fn skip_blanks(&self, offset: usize) -> usize {
        (offset..).find(|offset| !matches!(self.at(*offset), Some(' ' | '\t'))).unwrap_or(offset)
    }

    fn comment(&self, offset: usize) -> Option<&Range<usize>> {
        self.literals.iter().find(|(range, kind)| *kind == Literal::Comment && range.contains(&offset)).map(|(range, _)| range)
    }

    /// The sign that starts a line comment at the offset.
    fn line_sign(&self, offset: usize) -> Option<&'static str> {
        self.line_comments.iter().find(|sign| sign.chars().enumerate().all(|(i, c)| self.at(offset + i) == Some(c))).copied()
    }

    /// The line comment that a line's text ends with.
    fn line_comment(&self, end: usize) -> Option<usize> {
        self.comment(end - 1).map(|comment| comment.start).filter(|start| self.line_sign(*start).is_some())
    }

    /// `MarkdownJoinQuoteLinesHandler`: lines of one quote join without the second one's signs, and those of others don't.
    fn join_quoted(&mut self, end: usize, line: usize) -> bool {
        if self.doc.syntax().is_none_or(|syntax| syntax.language().name != "markdown") {
            return false;
        }
        let signs = |line: usize| {
            let signs: String = self.doc.line(line).chars().take_while(|c| matches!(c, ' ' | '\t' | '>')).collect();
            signs.contains('>').then_some(signs)
        };
        let (Some(own), Some(next)) = (signs(self.doc.position_of(end).0), signs(line)) else { return false };
        if own.trim() == next.trim() {
            self.caret.get_or_insert((end, 0));
            let text = self.doc.char_index(line, 0) + next.chars().count();
            self.edits.push((end..text, if self.at(text).is_none_or(|c| c == '\n') { "" } else { " " }.into()));
        }
        true
    }

    fn join_at(&mut self, end: usize, next: usize) {
        let own = self.line_comment(end);
        let start = self.run.take().or(own);
        let other = self.comment(next).filter(|comment| comment.start == next).and_then(|_| self.line_sign(next));
        let mut inserted = String::new();
        let mut next = next;
        let mut before = 0;
        match (start.filter(|_| own.is_some()), other) {
            (Some(start), Some(sign)) => {
                // Two line comments become one.
                next = self.skip_blanks(next + sign.chars().count());
                inserted.push(' ');
                self.run = Some(start);
            }
            (Some(start), None) if self.block_comment.is_some() => {
                // `tryConvertEndOfLineComment`: what follows would be in the comment.
                let (prefix, suffix) = self.block_comment.unwrap_or_default();
                let sign = self.line_sign(start).unwrap_or_default().chars().count();
                self.edits.push((start..start + sign, prefix.into()));
                let body = self.doc.text(start + sign, end);
                for (at, _) in body.match_indices(suffix) {
                    let at = start + sign + body[..at].chars().count();
                    self.edits.push((at + 1..at + 1, " ".into()));
                }
                if body.starts_with(' ') {
                    inserted.push(' ');
                }
                inserted.push_str(suffix);
                before = inserted.chars().count();
                inserted.push_str(self.spacing(end, next));
            }
            _ => {
                let (left, right) = (self.comment(end - 1), self.comment(next));
                let same = left.is_some() && left == right;
                if same && self.at(next) == Some('*') && self.at(next + 1) != Some('/') {
                    next = self.skip_blanks(next + 1);
                }
                inserted.push_str(if same { " " } else { self.spacing(end, next) });
            }
        }
        self.caret.get_or_insert((end, before));
        self.edits.push((end..next, inserted));
    }

    /// Without a formatter to ask, a space but inside parentheses and before what goes with the text before it.
    fn spacing(&self, end: usize, next: usize) -> &'static str {
        let tight = matches!(self.at(end - 1), Some('(' | '[')) || matches!(self.at(next), Some(')' | ']' | ',' | ';' | '.'));
        if tight && self.doc.syntax().is_some() { "" } else { " " }
    }

    /// `CommentJoinLinesHandler`, "Respect right margin": moves only the words that fit to the line comment above.
    fn fill_comment(&mut self, end: usize, next: &Range<usize>, margin: usize) -> bool {
        let (Some(_), Some(sign)) = (self.line_comment(end), self.line_sign(next.start)) else { return false };
        let words = self.skip_blanks(next.start + sign.chars().count());
        let (line, column) = self.doc.position_of(end);
        let line_end = self.doc.char_index(line + 1, self.doc.line_len(line + 1));
        if column > margin || column + (line_end - words.min(line_end)) < margin {
            return false;
        }
        let allowed = (words..=words + (margin - column).saturating_sub(1)).rev().find(|at| self.at(*at).is_none_or(char::is_whitespace));
        let Some(allowed) = allowed.filter(|allowed| *allowed > words) else {
            // Nothing fits: only the caret moves.
            self.caret = Some((words, 0));
            return true;
        };
        let moved = self.doc.text(words, allowed);
        self.edits.push((end..self.doc.char_index(line, self.doc.line_len(line)), format!(" {}", moved.trim_end())));
        self.edits.push((words..allowed + 1, String::new()));
        self.caret = Some((words, 0));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(name: &str, text: &str, margin: usize) -> String {
        let mut doc = Document::from_text(text);
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        let last = doc.line_count() - 1;
        let joined = join(&doc, 0, last, margin);
        for (range, text) in joined.edits.iter().rev() {
            doc.replace(range.start, range.end, text);
        }
        let mut text = doc.contents();
        if let Some(caret) = joined.caret {
            text.insert(text.char_indices().nth(caret).map_or(text.len(), |(at, _)| at), '|');
        }
        text
    }

    #[test]
    fn joins_code_with_a_space_where_one_belongs() {
        let rust = |text| joined("a.rs", text, 120);
        assert_eq!(rust("let a =  \r\n    1;"), "let a =| 1;");
        assert_eq!(rust("f(\n    a,\n    b\n)"), "f(|a, b)");
        assert_eq!(rust("a\n    .b()\n    ;"), "a|.b();");
        assert_eq!(rust("a;  \n  "), "a;|");
        assert_eq!(rust("  \n\n    b;"), "    |b;");
        assert_eq!(rust("a\n\n  \nb"), "a| b");
        assert_eq!(rust(" \n  "), "|");
        assert_eq!(joined("a.txt", "a\n.b", 120), "a| .b");
    }

    /// `MarkdownJoinQuoteLinesTest`
    #[test]
    fn joins_quoted_lines() {
        let quoted = |text| joined("a.md", text, 120);
        assert_eq!(quoted("> This is a\n> block quote."), "> This is a| block quote.");
        assert_eq!(quoted("> a\n> b\n> > c\n> d\n> e"), "> a| b\n> > c\n> d e");
        assert_eq!(quoted("- a\n  b"), "- a| b");
        assert_eq!(quoted("> a\nb"), "> a| b");
    }

    #[test]
    fn joins_comments() {
        let java = |text| joined("a.java", text, 120);
        assert_eq!(java("// a\n// b\n// c"), "// a| b c");
        assert_eq!(java("// a */ b\nint c;"), "/* a * / b */| int c;");
        assert_eq!(java("// a\n// b\nc();"), "/* a| b */ c();");
        assert_eq!(java("/*\n * a\n * b\n */"), "/*| a b */");
        assert_eq!(java("a(); // b\n\n"), "a(); // b|");
        assert_eq!(joined("a.rs", "/// a\n/// b", 120), "/// a| b");
        assert_eq!(joined("a.java", "// aaaa\n// bb cc", 11), "// aaaa bb\n// |cc");
        assert_eq!(joined("a.java", "// aaaa\n// bbbbbbbb", 11), "// aaaa\n// |bbbbbbbb");
    }
}
