// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/sh/core/src/com/intellij/sh/formatter/ShLineIndentProvider.java
// - plugins/textmate/src/org/jetbrains/plugins/textmate/editor/TextMateLineIndentProvider.kt

//! Blocks made of words, such as `do` and `end`: how far the lines in them go in, in shell scripts and Ruby.

use jolt_syntax::Literal;

use super::{Code, REACH, indent_style};

/// What a word does to a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Opens,
    /// Ends a part and starts the next one: `else`.
    Goes,
    Closes,
}

impl Code<'_> {
    pub(super) fn has_word_blocks(&self) -> bool {
        matches!(self.language(), "bash" | "ruby")
    }

    /// The words and signs of a piece of a line, a string being a `"`, without comments.
    fn words(&self, start: usize, end: usize) -> Vec<(usize, String)> {
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || self.language() == "bash" && "-./$:=*?~+@%#".contains(c);
        let mut words: Vec<(usize, String)> = Vec::new();
        let mut at = start;
        while at < end
            && let Some(c) = self.at(at)
        {
            if let Some((literal, kind)) = self.literals.iter().find(|(literal, _)| literal.contains(&at)) {
                if *kind == Literal::String {
                    words.push((at, "\"".to_owned()));
                }
                at = literal.end.max(at + 1);
                continue;
            }
            match words.last_mut() {
                _ if c.is_whitespace() => {}
                Some((from, word)) if is_word(c) && *from + word.chars().count() == at && word.chars().all(is_word) => word.push(c),
                _ => words.push((at, c.to_string())),
            }
            at += 1;
        }
        words
    }

    /// The words of a line up to `end` that open and close blocks.
    fn blocks(&self, start: usize, end: usize) -> Vec<(usize, Block)> {
        let words = self.words(start, end);
        let before = |index: usize| index.checked_sub(1).map(|index| words[index].1.as_str());
        let mut blocks = Vec::new();
        if self.language() == "bash" {
            for (index, (at, word)) in words.iter().enumerate() {
                let is_command = before(index).is_none_or(|before| {
                    matches!(before, ";" | "&" | "|" | "(" | "{" | "!" | "if" | "then" | "elif" | "else" | "do" | "while" | "until")
                });
                let block = match word.as_str() {
                    "if" | "while" | "until" | "for" | "select" | "case" => Block::Opens,
                    "then" | "do" | "else" | "elif" => Block::Goes,
                    "fi" | "done" | "esac" => Block::Closes,
                    _ => continue,
                };
                if is_command {
                    blocks.push((*at, block));
                }
            }
            return blocks;
        }
        // The `do` of a loop belongs to its first word.
        let mut is_loop = false;
        for (index, (at, word)) in words.iter().enumerate() {
            let (left, right) = (at.checked_sub(1).and_then(|at| self.at(at)), self.at(at + word.chars().count()));
            let is_symbol = left == Some(':') && at.checked_sub(2).and_then(|at| self.at(at)) != Some(':');
            let is_key = right == Some(':') && self.at(at + word.chars().count() + 1) != Some(':');
            if matches!(left, Some('.' | '@' | '$')) || is_symbol || is_key || matches!(right, Some('?' | '!')) {
                continue;
            }
            // Behind something, these only go with it: `a if b`.
            let starts = before(index).is_none_or(|before| {
                matches!(before, "=" | "(" | "[" | "{" | "," | ";" | "|" | "&" | "!" | ">" | "then" | "do" | "else" | "and" | "or" | "not")
            });
            let block = match word.as_str() {
                "begin" | "class" | "module" => Block::Opens,
                "def" if !self.is_endless(&words[index + 1..]) => Block::Opens,
                "do" if !std::mem::take(&mut is_loop) => Block::Opens,
                "if" | "unless" | "case" if starts => Block::Opens,
                "while" | "until" | "for" if starts => {
                    is_loop = true;
                    Block::Opens
                }
                "else" | "elsif" | "ensure" | "rescue" | "when" | "in" if index == 0 => Block::Goes,
                "end" => Block::Closes,
                _ => continue,
            };
            blocks.push((*at, block));
        }
        blocks
    }

    /// Whether what follows `def` is a method of one expression: `a(b) = c`.
    fn is_endless(&self, words: &[(usize, String)]) -> bool {
        let mut depth = 0;
        for (index, (at, word)) in words.iter().enumerate() {
            match word.as_str() {
                "(" => depth += 1,
                ")" => depth -= 1,
                "=" if depth == 0 => return index > 0 && self.before(*at).is_some_and(char::is_whitespace),
                _ => {}
            }
        }
        false
    }

    /// The indentation of the line with the word that opens the block around `offset`.
    fn indent_of_block(&self, offset: usize) -> Option<String> {
        let (mut depth, mut end) = (0, offset);
        while offset - end < REACH {
            let start = self.line_start(end);
            for (at, block) in self.blocks(start, end).into_iter().rev() {
                match block {
                    Block::Closes => depth += 1,
                    Block::Opens if depth == 0 => return Some(self.line_indent(at)),
                    Block::Opens => depth -= 1,
                    Block::Goes => {}
                }
            }
            end = start.checked_sub(1)?;
        }
        None
    }

    /// The indentation of a line after the character at `previous`, by the words before it and the one at `next`.
    pub(super) fn indent_after_words(&self, previous: usize, next: usize) -> Option<String> {
        if !self.has_word_blocks() {
            return None;
        }
        if let Some((_, Block::Goes | Block::Closes)) = self.blocks(next, self.line_end_offset(next)).first().filter(|(at, _)| *at == next)
            && let Some(indent) = self.indent_of_block(previous + 1)
        {
            return Some(indent);
        }
        let start = self.line_start(previous);
        let own = self.line_indent(previous);
        let words = self.words(start, previous + 1);
        let blocks = self.blocks(start, previous + 1);
        let last = words.last()?;
        if self.language() == "bash" {
            if matches!(blocks.last(), Some((at, Block::Goes)) if *at == last.0 && last.1 != "elif") {
                return Some(self.deeper(&own));
            }
            // `isInCasePattern`.
            let closing = words.iter().position(|(_, word)| word == ")");
            let starts_case = closing.is_some_and(|closing| closing > 0 && words[..closing].iter().all(|(_, word)| word != "("));
            // `CASE_END`.
            let signs: String = words.iter().rev().map_while(|(_, word)| word.chars().next().filter(|c| matches!(c, ';' | '&'))).collect();
            if matches!(signs.as_str(), ";;" | "&;" | "&;;") {
                let (level, _) = indent_style(self.style_of, self.typing);
                let shorter = || match own.strip_suffix('\t') {
                    Some(shorter) => shorter.to_owned(),
                    None => own[..own.len().saturating_sub(level)].to_owned(),
                };
                return Some(if starts_case { own } else { shorter() });
            }
            return starts_case.then(|| self.deeper(&own));
        }
        // What isn't finished goes on.
        let sign = last.1.as_str();
        let is_or = sign == "|" && previous.checked_sub(1).and_then(|at| self.at(at)) == Some('|');
        if is_or || matches!(sign, "(" | "[" | "{" | "," | "." | "=" | "+" | "-" | "*" | "/" | "%" | "&" | "<" | "\\") {
            return None;
        }
        let mut open = 0;
        for (_, block) in &blocks {
            match block {
                Block::Opens => open += 1,
                Block::Goes => {
                    let then = words.iter().position(|(_, word)| word == "then");
                    open = usize::from(then.is_none_or(|then| then + 1 == words.len()));
                }
                Block::Closes => open = open.saturating_sub(1),
            }
        }
        // The names a block in braces starts with: `a { |b|`.
        let brace = words.iter().rposition(|(_, word)| word == "{");
        let names = brace.map(|brace| &words[brace + 1..]).filter(|names| names.len() > 1);
        let ends_names = names.is_some_and(|names| names[0].1 == "|" && names.iter().filter(|(_, word)| word == "|").count() == 2);
        (open > 0 || sign == "|" && ends_names).then(|| self.deeper(&own))
    }

    /// Where the word that `character` ends goes when it closes a block, by what `decreaseIndentPattern` has for Ruby: the line's
    /// new start.
    pub(super) fn closed_by_word(&self, caret: usize, character: char) -> Option<String> {
        let start = self.line_start(caret);
        let from = self.skip_blanks(start);
        if self.language() != "ruby" || from >= caret || self.at(caret).is_some_and(|c| c.is_alphanumeric()) || self.is_in_literal(caret) {
            return None;
        }
        let line = self.document.text(from, caret) + &character.to_string();
        if !matches!(line.as_str(), "end" | "else" | "elsif" | "rescue" | "ensure" | "when " | "in ") {
            return None;
        }
        let indent = self.indent_of_block(start.checked_sub(1)?)?;
        (indent != self.document.text(start, from)).then(|| indent + &line)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{enter, typed};

    #[test]
    fn enter_in_shell_scripts() {
        let cases = [
            ("if a; then|", "if a; then\n  |"),
            ("  if a; then|\n  fi", "  if a; then\n    |\n  fi"),
            ("if a\nthen # c|", "if a\nthen # c\n  |"),
            ("for a in b; do|", "for a in b; do\n  |"),
            ("if a; then\n  b\nelse|\nfi", "if a; then\n  b\nelse\n  |\nfi"),
            ("if a; then\n  b\nelif c; then|", "if a; then\n  b\nelif c; then\n  |"),
            ("if a; then|fi", "if a; then\n|fi"),
            ("if a; then\n  b|fi", "if a; then\n  b\n|fi"),
            ("if a; then\n  b\nfi|", "if a; then\n  b\nfi\n|"),
            ("case x in|", "case x in\n|"),
            ("case x in\n  a)|\nesac", "case x in\n  a)\n    |\nesac"),
            ("case x in\n  a|b)|", "case x in\n  a|b)\n    |"),
            ("case x in\n  *)|", "case x in\n  *)\n    |"),
            ("case x in\n  \"a\")|", "case x in\n  \"a\")\n    |"),
            ("case x in\n  a)\n    b\n    ;;|", "case x in\n  a)\n    b\n    ;;\n  |"),
            ("case x in\n  a)\n    b ;;|", "case x in\n  a)\n    b ;;\n  |"),
            ("case x in\n  a) b ;;|", "case x in\n  a) b ;;\n  |"),
            // Words that only look like it.
            ("echo then|", "echo then\n|"),
            ("echo \"then|\"", "echo \"then\n|\""),
            ("a (b)|", "a (b)\n|"),
        ];
        for (text, expected) in cases {
            assert_eq!(enter("a.sh", text), expected, "{text}");
        }
    }

    #[test]
    fn enter_in_ruby() {
        let deeper = [
            "def a",
            "def a(b)",
            "private def a",
            "def a=(b)",
            "def ==(b)",
            "class A < B",
            "class << self",
            "module A",
            "if a",
            "unless a",
            "while a do",
            "a.each do",
            "a.each do |b|",
            "a { |b|",
            "x = if a",
            "x = case a",
            "for a in b",
            "case a",
            "begin",
            "def a # c",
        ];
        for line in deeper {
            assert_eq!(enter("a.rb", &format!("{line}|")), format!("{line}\n  |"));
        }
        for line in ["x if a", "return unless a", "if a then b end", "def a; end", "def a(b) = c", "a.class", "b :if", "end", "# def a"] {
            assert_eq!(enter("a.rb", &format!("{line}|")), format!("{line}\n|"));
        }
        assert_eq!(enter("a.rb", "case a\nwhen 1|"), "case a\nwhen 1\n  |");
        assert_eq!(enter("a.rb", "case a\nwhen 1 then b|"), "case a\nwhen 1 then b\n|");
        assert_eq!(enter("a.rb", "begin\n  a\nrescue B => c|"), "begin\n  a\nrescue B => c\n  |");
        assert_eq!(enter("a.rb", "def a\n  b|end"), "def a\n  b\n|end");
    }

    #[test]
    fn typing_the_end_of_a_block_in_ruby() {
        let cases = [
            ("def a\n  b\n  en|", 'd', "def a\n  b\nend|"),
            ("  if a\n    b\n    els|", 'e', "  if a\n    b\n  else|"),
            ("case a\nwhen 1\n  b\n  when|", ' ', "case a\nwhen 1\n  b\nwhen |"),
            ("def a\n  b do |c|\n    d\n    en|\nend", 'd', "def a\n  b do |c|\n    d\n  end|\nend"),
            ("def a\n  b.each do\n    c\n  end\n  en|", 'd', "def a\n  b.each do\n    c\n  end\nend|"),
            ("def a\nen|", 'd', "-"),
            ("def a\n  # en|", 'd', "-"),
            ("  en|", 'd', "-"),
        ];
        for (text, character, expected) in cases {
            assert_eq!(typed("a.rb", text, character), expected, "{text}");
        }
    }
}
