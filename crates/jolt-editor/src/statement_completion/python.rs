// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// python/python-syntax/src/com/jetbrains/python/codeInsight/editorActions/smartEnter/PySmartEnterProcessor.java in
// intellij-community, and the fixers and enter processors in its folder.

//! Complete Current Statement in Python, whose blocks start with a colon.

use super::*;

impl Source<'_> {
    pub(super) fn complete_python(&self, index: usize) -> Fix {
        let mut fix = Changes::default();
        if let Some(fixed) = self.complete_docstring(index) {
            return fixed;
        }
        let first = self.python_start(index);
        let last = self.python_end(first, index);
        for at in first..=last {
            if let Kind::Text(Some(end)) = self.tokens[at].kind {
                let text = &self.text[self.start(at) - self.base..self.end(at) - self.base];
                let quotes = text.iter().rev().take_while(|c| end.starts_with(**c)).count().min(end.len() - 1);
                let is_started = end.len() == 3 && text.len() > 3 + quotes;
                fix.put(self.end(at), &end[if is_started { quotes } else { 0 }..]);
            }
        }
        let is_async = self.word(first) == "async" && last > first;
        let word = first + usize::from(is_async);
        let name = self.word(word);
        let is_match = name == "match" && {
            // `match` is a name too.
            let next = self.next(word).filter(|next| *next <= last);
            let is_checked = next.is_some_and(|next| {
                let is_apart = self.start(next) > self.end(word);
                match self.tokens[next].kind {
                    Kind::Word => !matches!(self.word(next), "and" | "or" | "in" | "is" | "if" | "not"),
                    Kind::Number | Kind::Text(_) => true,
                    Kind::Sign('(' | '[' | '{' | '-' | '*' | '~') => is_apart,
                    Kind::Sign(':') => true,
                    _ => false,
                }
            });
            next.is_none() || is_checked
        };
        let is_case = name == "case" && last > word && !self.is(word + 1, '=') && !self.is(word + 1, '.') || name == "case" && last == word;
        let has_block = is_match
            || is_case
            || matches!(name, "if" | "elif" | "while" | "else" | "try" | "finally" | "for" | "except" | "with" | "def" | "class");
        let open = self.python_open(first, last);
        let closers: String = open
            .iter()
            .rev()
            .map(|index| {
                if self.is(*index, '(') {
                    ')'
                } else if self.is(*index, '[') {
                    ']'
                } else {
                    '}'
                }
            })
            .collect();
        if !has_block {
            if let Some(fix) = self.complete_item(index) {
                return fix;
            }
            if closers.is_empty() && fix.edits.is_empty() {
                return Fix::only(self.caret, Then::NewLine);
            }
            fix.put(self.end(last), &closers);
            return fix.done(At::Offset(self.end(last)), Then::Stay);
        }
        let colon = self.outer(word, last).find(|index| {
            self.is(*index, ':') && !self.outer(word, *index).any(|index| self.word(index) == "lambda" && !self.is(index + 2, ':'))
        });
        if colon.is_some_and(|colon| index > colon) {
            // The statement after the colon, on the same line.
            fix.put(self.end(last), &closers);
            let then = if fix.edits.is_empty() { Then::NewLine } else { Then::Stay };
            return fix.done(At::Offset(self.end(last)), then);
        }
        let tail = colon.map_or(last, |colon| self.previous(colon).unwrap_or(word));
        let end = self.end(tail);
        if name == "def" {
            self.complete_parameters(word, tail, &closers, &mut fix);
        } else if !(name == "match" && tail == word) {
            fix.put(end, &closers);
        }
        self.complete_python_header(word, tail, colon, &mut fix);
        if is_match && fix.caret.is_none() && self.has_no_block(first, colon.unwrap_or(last)) {
            let text = format!("\n{}{}case :", self.indent_text(first), self.unit);
            fix.put(colon.map_or(end, |colon| self.end(colon)), &text);
            let edit = fix.edits.len() - 1;
            return fix.done(At::Edit(edit, text.chars().count() - 1), Then::Stay);
        }
        let is_changed = !fix.edits.is_empty();
        let header_end = colon.map_or(end, |colon| self.end(colon));
        if self.has_no_block(first, colon.unwrap_or(last)) || !is_changed {
            return fix.done(At::Offset(header_end), Then::NewLine);
        }
        fix.done(At::Offset(self.block_end(first, last)), Then::Stay)
    }

    /// The colon and what has to come before it (`PyConditionalStatementPartFixer` and the others).
    fn complete_python_header(&self, word: usize, tail: usize, colon: Option<usize>, fix: &mut Changes) {
        let end = self.end(tail);
        let name = self.word(word);
        let is_empty = tail == word;
        let find = |name: &str| self.outer(word, tail).find(|index| self.word(*index) == name);
        // What is put before the colon, and the caret in it.
        if name == "class" && self.is(word + 1, '(') {
            fix.caret = Some(At::Before(self.start(word + 1)));
        }
        let gap = match name {
            "if" | "elif" | "while" | "case" | "match" if is_empty => Some((" ", 1)),
            "case" if find("if") == Some(word + 1) => {
                let guard = word + 1;
                fix.edits.push((self.end(word)..self.start(guard), "  ".into()));
                fix.caret = Some(At::Edit(fix.edits.len() - 1, 1));
                (tail == guard).then_some((" ", 1))
            }
            "case" if self.word(tail) == "if" => Some((" ", 1)),
            "for" if is_empty => Some(("  in ", 1)),
            "for" if find("in").is_none() => Some((" in ", 4)),
            "for" if self.word(tail) == "in" => Some((" ", 1)),
            "class" if is_empty => Some((" ", 1)),
            "with" if is_empty => Some((" ", 1)),
            "with" if self.word(tail) == "as" => Some((" ", 1)),
            _ => None,
        };
        if name == "with" && gap.is_none() {
            // The first of several without a name.
            let inside = (word..=tail)
                .find(|index| self.word(*index) == "as" && self.tokens.get(index + 1).is_none_or(|next| !matches!(next.kind, Kind::Word)));
            if let Some(name) = inside {
                let has_space = self.text.get(self.end(name) - self.base) == Some(&' ');
                if !has_space {
                    fix.put(self.end(name), " ");
                    fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 1));
                } else {
                    fix.caret.get_or_insert(At::Before(self.end(name) + 1));
                }
            }
        }
        let Some(colon) = colon else {
            let (text, caret) = gap.unwrap_or(("", 0));
            fix.put(end, &format!("{text}:"));
            if gap.is_some() {
                fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, caret));
            }
            return;
        };
        if gap.is_some() && fix.caret.is_none() {
            if self.start(colon) == end {
                fix.put(end, " ");
                fix.caret = Some(At::Edit(fix.edits.len() - 1, 1));
            } else {
                fix.caret = Some(At::Before(self.start(colon)));
            }
        }
    }

    /// `PyParameterListFixer` and `PyFunctionFixer`.
    fn complete_parameters(&self, word: usize, tail: usize, closers: &str, fix: &mut Changes) {
        let end = self.end(tail);
        let open = (word..=tail).find(|index| self.is(*index, '('));
        if open.is_some_and(|open| self.pairs[open].is_some()) {
            return fix.put(end, closers);
        }
        let parameter = self.receiver(word);
        let is_nameless = !self.is_word(word + 1) || word == tail;
        match open {
            None => {
                fix.put(end, &format!("{}({parameter})", if is_nameless { " " } else { "" }));
                if is_nameless {
                    fix.caret = Some(At::Edit(fix.edits.len() - 1, 1));
                }
            }
            Some(open) if open == tail => fix.put(end, &format!("{parameter}{closers}")),
            Some(_) => fix.put(end, closers),
        }
    }

    /// The first parameter of a method in a class.
    fn receiver(&self, function: usize) -> &'static str {
        let indent = self.indent(function);
        let starts =
            || (0..function).rev().filter(|index| self.tokens[*index].indent.is_some() && self.tokens[*index].kind != Kind::Comment);
        let is_in_class = starts().find(|index| self.indent(*index) < indent).is_some_and(|index| self.word(index) == "class");
        if !is_in_class {
            return "";
        }
        let decorators: Vec<_> = starts().take_while(|index| self.indent(*index) == indent && self.is(*index, '@')).collect();
        let is = |name: &str| decorators.iter().any(|index| self.word(index + 1) == name);
        if is("staticmethod") {
            ""
        } else if is("classmethod") {
            "cls"
        } else {
            "self"
        }
    }

    /// `PyCollectionLiteralFixer`: a comma after the item of a list over several lines, or a colon after a key.
    fn complete_item(&self, index: usize) -> Option<Fix> {
        let opener = if matches!(self.tokens[index].kind, Kind::Sign('(' | '[' | '{')) && self.pairs[index].is_none() {
            return None;
        } else {
            self.opener(self.pairs[index].filter(|pair| *pair < index).unwrap_or(index))?
        };
        let close = self.pairs[opener].filter(|pair| *pair > index)?;
        let is_call = !self.is(opener, '{')
            && self.previous(opener).is_some_and(|before| {
                let is_name =
                    self.is_word(before) && !matches!(self.word(before), "return" | "in" | "and" | "or" | "not" | "if" | "else" | "yield");
                (is_name || self.is(before, ')') || self.is(before, ']')) && self.end(before) == self.start(opener)
            });
        let has_commas = self.outer(opener + 1, close).any(|index| self.is(index, ','));
        if is_call || self.is(opener, '(') && !has_commas {
            return None;
        }
        // The last token of the item, which ends the line.
        let line = self.line_after(index);
        let mut last = None;
        let mut colon = None;
        for at in self.outer(opener + 1, close) {
            if at == close {
                break;
            }
            let end = self.pairs[at].filter(|pair| *pair > at).unwrap_or(at);
            if self.is(at, ',') {
                if at >= index {
                    break;
                }
                (last, colon) = (None, None);
                continue;
            }
            if self.is(at, ':') {
                colon = Some(at);
            }
            if last.is_some() && self.tokens[at].line > line {
                break;
            }
            last = Some(end);
        }
        let last = last?;
        let next = self.next(last)?;
        if self.line_after(last) != line || self.tokens[next].line == line {
            return None;
        }
        let mut fix = Changes::default();
        let is_dictionary = self.is(opener, '{') && self.outer(opener + 1, close).any(|index| self.is(index, ':'));
        let unpacks = {
            let mut first = last;
            while let Some(before) = self.previous(first).filter(|before| *before > opener && !self.is(*before, ',')) {
                first = self.pairs[before].filter(|pair| *pair < before).unwrap_or(before);
            }
            self.is(first, '*')
        };
        if is_dictionary && colon.is_none() && !unpacks {
            fix.put(self.end(last), ": ");
            return Some(fix.done(At::Offset(self.end(last)), Then::Stay));
        }
        if colon == Some(last) {
            return None;
        }
        fix.put(self.end(last), ",");
        Some(fix.done(At::Offset(self.end(last)), Then::NewLine))
    }

    /// `GoogleDocStringSectionFixer`: `Args` in a documentation string gets a colon and an indented line.
    fn complete_docstring(&self, index: usize) -> Option<Fix> {
        const SECTIONS: &[&str] = &[
            "args",
            "arguments",
            "parameters",
            "params",
            "keyword args",
            "keyword arguments",
            "other parameters",
            "attributes",
            "methods",
            "returns",
            "return",
            "yields",
            "yield",
            "raises",
            "raise",
            "example",
            "examples",
            "note",
            "notes",
            "references",
            "see also",
            "warns",
            "warnings",
        ];
        let is_docstring = matches!(self.tokens[index].kind, Kind::Text(_)) && self.tokens[index].indent.is_some();
        let caret = self.caret - self.base;
        if !is_docstring || self.caret >= self.end(index) {
            return None;
        }
        let start = self.text[..caret].iter().rposition(|c| *c == '\n').map_or(0, |at| at + 1);
        let end = self.text[caret..].iter().position(|c| *c == '\n').map_or(self.text.len(), |at| caret + at);
        let line: String = self.text[start..end].iter().collect();
        let trimmed = line.trim();
        let title = trimmed.strip_suffix(':').unwrap_or(trimmed);
        if self.base + start <= self.start(index) || !SECTIONS.contains(&title.to_lowercase().as_str()) {
            return None;
        }
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let colon = if title.len() == trimmed.len() { ":" } else { "" };
        let text = format!("{colon}\n{indent}{}", self.unit);
        let at = self.base + start + line.trim_end().chars().count();
        let length = text.chars().count();
        Some(Fix { edits: vec![(at..self.base + end, text)], caret: At::Edit(0, length), then: Then::Stay })
    }

    /// The first token of the statement: its line's, or that of the line where a bracket around it opens.
    fn python_start(&self, index: usize) -> usize {
        let mut at = index;
        loop {
            at = (0..=at).rev().find(|at| self.tokens[*at].indent.is_some()).unwrap_or(0);
            let around = self
                .opener(at)
                .filter(|opener| self.pairs[*opener].is_some_and(|pair| pair >= at) || self.indent(*opener) < self.indent(at));
            let continues = at > 0 && self.is(at - 1, '\\');
            match around {
                Some(opener) => at = opener,
                None if continues => at -= 1,
                None => return at,
            }
        }
    }

    /// The last token of the statement's own lines.
    fn python_end(&self, first: usize, index: usize) -> usize {
        let mut last = first;
        let mut at = first;
        while let Some(token) = self.tokens.get(at) {
            if token.kind == Kind::Comment {
                at += 1;
                continue;
            }
            if at > index && token.indent.is_some() && !self.is(last, '\\') {
                break;
            }
            last = self.pairs[at].filter(|pair| *pair > at).unwrap_or(at);
            at = last + 1;
        }
        last
    }

    fn python_open(&self, first: usize, last: usize) -> Vec<usize> {
        self.outer(first, last).filter(|index| self.is_opening(*index) && self.pairs[*index].is_none()).collect()
    }

    /// Whether nothing follows a header that is indented more.
    fn has_no_block(&self, first: usize, last: usize) -> bool {
        self.next(last).is_none_or(|next| self.tokens[next].indent.is_some() && self.indent(next) <= self.indent(first))
    }

    fn block_end(&self, first: usize, last: usize) -> usize {
        let mut end = last;
        for at in last + 1..self.tokens.len() {
            if self.tokens[at].indent.is_some_and(|indent| indent <= self.indent(first)) {
                break;
            }
            if self.tokens[at].kind != Kind::Comment {
                end = at;
            }
        }
        self.end(end)
    }
}
