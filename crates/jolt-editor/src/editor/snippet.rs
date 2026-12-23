// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateState.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/EscapeHandler.java

//! Snippets of a language server (LSP's snippet syntax): their text, and going through their
//! placeholders as through a live template's variables.

use std::ops::Range;

use super::*;

/// A snippet's text and its places to stop at, by number, `$0` last.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Snippet {
    pub text: String,
    pub stops: Vec<Range<usize>>,
}

impl Snippet {
    pub fn parse(source: &str) -> Self {
        let characters: Vec<char> = source.chars().collect();
        let mut parser = Parser { source: &characters, at: 0, text: Vec::new(), stops: Vec::new() };
        parser.run(false);
        let mut stops = parser.stops;
        if stops.iter().all(|(number, _)| *number != 0) {
            stops.push((0, parser.text.len()..parser.text.len()));
        }
        // The final one last. Only the first place of a number is one to stop at.
        stops.sort_by_key(|(number, _)| (*number == 0, *number));
        stops.dedup_by_key(|(number, _)| *number);
        Self { text: parser.text.into_iter().collect(), stops: stops.into_iter().map(|(_, range)| range).collect() }
    }
}

/// A snippet's text, without its places to stop at.
pub fn plain_text(source: &str) -> String {
    Snippet::parse(source).text
}

struct Parser<'a> {
    source: &'a [char],
    at: usize,
    text: Vec<char>,
    stops: Vec<(usize, Range<usize>)>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.source.get(self.at).copied()
    }

    fn eat(&mut self, character: char) -> bool {
        let found = self.peek() == Some(character);
        self.at += usize::from(found);
        found
    }

    fn word(&mut self, is_part: impl Fn(char) -> bool) -> String {
        let start = self.at;
        while self.peek().is_some_and(&is_part) {
            self.at += 1;
        }
        self.source[start..self.at].iter().collect()
    }

    /// Reads up to the end, or to the brace that ends a placeholder.
    fn run(&mut self, nested: bool) {
        while let Some(character) = self.peek() {
            self.at += 1;
            match character {
                '\\' if matches!(self.peek(), Some('$' | '}' | '\\')) => {
                    self.text.push(self.source[self.at]);
                    self.at += 1;
                }
                '}' if nested => return,
                '$' => {
                    if !self.placeholder() {
                        self.text.push('$');
                    }
                }
                _ => self.text.push(character),
            }
        }
    }

    /// What follows a `$`; false if it is just that.
    fn placeholder(&mut self) -> bool {
        let start = self.at;
        let braces = self.eat('{');
        // A number ends where its digits do: `$0name` is a stop before "name".
        let is_number = self.peek().is_some_and(|first| first.is_ascii_digit());
        let name = self.word(|character| character.is_ascii_digit() || !is_number && (character.is_ascii_alphabetic() || character == '_'));
        let number = name.parse::<usize>().ok();
        if name.is_empty() || is_number && number.is_none() {
            self.at = start;
            return false;
        }
        let from = self.text.len();
        if braces && !self.eat('}') {
            if self.eat(':') {
                self.run(true);
            } else if self.eat('|') {
                // The first of the choices.
                let mut first = true;
                while let Some(character) = self.peek() {
                    self.at += 1;
                    match character {
                        '\\' if self.peek().is_some() => {
                            if first {
                                self.text.push(self.source[self.at]);
                            }
                            self.at += 1;
                        }
                        ',' => first = false,
                        '|' if self.eat('}') => break,
                        _ if first => self.text.push(character),
                        _ => {}
                    }
                }
            } else {
                // A transformation, which is left out.
                self.word(|character| character != '}');
                self.eat('}');
            }
        }
        // Variables have no value here, so their default stays.
        if let Some(number) = number {
            self.stops.push((number, from..self.text.len()));
        }
        true
    }
}

/// A snippet whose places are being filled in (`TemplateState`).
#[derive(Debug, PartialEq)]
pub(super) struct Template {
    range: Range<usize>,
    stops: Vec<Range<usize>>,
    current: usize,
}

impl Template {
    /// Follows a change of the text; whether it is still in place.
    fn changed(&mut self, start: usize, end: usize, inserted: usize) -> bool {
        let current = self.stops[self.current].clone();
        if start < current.start || end > current.end {
            // Text before or after it leaves it as it is.
            if start < self.range.end && end > self.range.start || start == end && self.range.start < start && start < self.range.end {
                return false;
            }
            if end <= self.range.start {
                let moved = |offset: usize| offset + inserted - (end - start);
                self.range = moved(self.range.start)..moved(self.range.end);
                self.stops.iter_mut().for_each(|stop| *stop = moved(stop.start)..moved(stop.end));
            }
            return true;
        }
        let moved = |offset: usize| offset + inserted - (end - start);
        self.range.end = moved(self.range.end);
        for (index, stop) in self.stops.iter_mut().enumerate() {
            if index == self.current {
                stop.end = moved(stop.end);
            } else if stop.start >= end {
                *stop = moved(stop.start)..moved(stop.end);
            } else if stop.end >= end {
                // Around the current one.
                stop.end = moved(stop.end);
            }
        }
        true
    }
}

impl Editor {
    /// Starts going through a snippet just inserted at `at`.
    pub(super) fn start_template(&mut self, at: usize, snippet: &Snippet, cx: &mut Context<Self>) {
        let place = |range: &Range<usize>| at + range.start..at + range.end;
        let stops: Vec<_> = snippet.stops.iter().map(place).collect();
        let Some(first) = stops.first().cloned() else { return };
        let is_done = stops.len() == 1 && first.is_empty();
        if !is_done {
            let range = at..at + snippet.text.chars().count();
            self.templates.push(Template { range, stops, current: 0 });
        }
        self.select_stop(first, cx);
    }

    fn select_stop(&mut self, stop: Range<usize>, cx: &mut Context<Self>) {
        self.anchor = (!stop.is_empty()).then(|| self.position_of(stop.start));
        self.move_caret(self.position_of(stop.end), cx);
        cx.notify();
    }

    /// The keys of a template (`NextTemplateVariable`, `PreviousTemplateVariable` and Escape); whether
    /// the action was one.
    pub(super) fn template_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let caret = self.caret_offset();
        // Leaving it with the caret ends it at the next key, unlike in IntelliJ, where Tab would go back.
        while self.templates.last().is_some_and(|template| !(template.range.start..=template.range.end).contains(&caret)) {
            self.templates.pop();
        }
        let Some(template) = self.templates.last_mut() else { return false };
        match id {
            "EditorTab" | "EditorEnter" => {
                template.current += 1;
                let next = template.stops.get(template.current).cloned();
                if template.current + 1 >= template.stops.len() {
                    let end = template.range.end;
                    self.templates.pop();
                    self.select_stop(next.unwrap_or(end..end), cx);
                } else if let Some(next) = next {
                    self.select_stop(next, cx);
                }
                true
            }
            "EditorUnindentSelection" => {
                if let Some(previous) = template.current.checked_sub(1) {
                    template.current = previous;
                    let stop = template.stops[previous].clone();
                    self.select_stop(stop, cx);
                }
                true
            }
            // `EscapeHandler`: the selection goes first.
            "EditorEscape" => {
                if self.anchor.take().is_none() {
                    self.templates.pop();
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub(super) fn templates_changed(&mut self, start: usize, end: usize, inserted: usize) {
        self.templates.retain_mut(|template| template.changed(start, end, inserted));
    }

    /// The places to outline: the current one's and the others' (`LIVE_TEMPLATE_ATTRIBUTES` and
    /// `LIVE_TEMPLATE_INACTIVE_SEGMENT`). The last place, where the caret ends, has none.
    pub(super) fn template_outlines(&self) -> Vec<(Range<usize>, &'static str)> {
        let renamed = self.renamed_place().map(|place| (place, "LIVE_TEMPLATE_ATTRIBUTES"));
        let Some(template) = self.templates.last() else { return renamed.into_iter().collect() };
        let segments = template.stops[..template.stops.len() - 1].iter().enumerate();
        segments
            .map(|(index, stop)| {
                (stop.clone(), if index == template.current { "LIVE_TEMPLATE_ATTRIBUTES" } else { "LIVE_TEMPLATE_INACTIVE_SEGMENT" })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(source: &str) -> (String, Vec<Range<usize>>) {
        let Snippet { text, stops } = Snippet::parse(source);
        (text, stops)
    }

    #[test]
    fn snippets() {
        assert_eq!(parsed("max(${1:a}, ${2:b})$0"), ("max(a, b)".into(), vec![4..5, 7..8, 9..9]));
        assert_eq!(parsed("$0;$1"), (";".into(), vec![1..1, 0..0]));
        assert_eq!(parsed("${1:Some($2)}"), ("Some()".into(), vec![0..6, 5..5, 6..6]));
        assert_eq!(parsed(r"\$a \} { } $ $- ${"), ("$a } { } $ $- ${".into(), vec![16..16]));
        assert_eq!(parsed("${1|one,two|} $1"), ("one ".into(), vec![0..3, 4..4]));
        assert_eq!(parsed("${TM_NAME:x} $UNKNOWN."), ("x .".into(), vec![3..3]));
        assert_eq!(parsed("${1/(.*)/x/}é$0"), ("é".into(), vec![0..0, 1..1]));
        assert_eq!(parsed("let $0var_name = 1;"), ("let var_name = 1;".into(), vec![4..4]));
    }

    #[test]
    fn a_template_follows_the_text() {
        // "f(a, b)"
        let mut template = Template { range: 10..17, stops: vec![12..13, 15..16, 17..17], current: 0 };
        assert!(template.changed(12, 13, 3));
        assert_eq!((template.range.clone(), template.stops.clone()), (10..19, vec![12..15, 17..18, 19..19]));
        assert!(template.changed(15, 15, 1));
        assert_eq!(template.stops, [12..16, 18..19, 20..20]);
        assert!(template.changed(0, 0, 5));
        assert_eq!(template.stops, [17..21, 23..24, 25..25]);
        assert!(template.changed(40, 41, 0));
        assert!(!template.changed(22, 23, 0));
    }
}
