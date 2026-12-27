// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/yaml/src/smart/YAMLCopyPasteProcessor.java
// - plugins/yaml/src/psi/impl/YAMLBlockMappingImpl.java (`getOrCreateKeySequence`)
// - plugins/yaml/src/YAMLElementGenerator.java (`createChainedKey`)
// - plugins/yaml/src/refactoring/rename/YamlKeyValueRenameInputValidator.java

//! Copying and pasting in YAML, where the indentation is the structure.

use std::ops::Range;

use super::yaml::{Line, indent_of};
use super::{Code, Edit, is_blank};

/// The lines of a mapping, by where they start, and the column of its keys.
struct Mapping {
    lines: Vec<(usize, String)>,
    column: usize,
}

impl Mapping {
    /// Where the line with `key` is among the lines.
    fn find(&self, key: &str) -> Option<(usize, Line)> {
        self.lines.iter().enumerate().find_map(|(index, (_, text))| {
            let line = Line::read(text);
            (line.key == Some(self.column) && line.key_text(text).as_deref() == Some(key)).then_some((index, line))
        })
    }
}

/// `createChainedKey`.
fn chained(keys: &[&str], column: usize) -> String {
    let lines =
        keys.iter().enumerate().map(|(index, key)| format!("{}{key}:", " ".repeat(if index == 0 { 0 } else { column + 2 * index })));
    lines.collect::<Vec<_>>().join("\n")
}

/// `CONFIG_KEY_SEQUENCE_PATTERN` and `separateCompositeKey`: the keys of `one.two.three`, with a colon after it or not.
fn key_sequence(text: &str) -> Option<Vec<&str>> {
    let text = text.trim_end();
    let text = text.strip_suffix(':').unwrap_or(text);
    let dots = text.len() - text.trim_start_matches('.').len();
    let mut keys: Vec<_> = text[dots..].split('.').collect();
    let is_part = |key: &&str| !key.starts_with(['{', '}', '[', ']']) && !key.is_empty() && !key.contains(char::is_whitespace);
    if keys.len() < 2 || !keys.iter().all(is_part) {
        return None;
    }
    keys[0] = &text[..dots + keys[0].len()];
    keys.iter().all(|key| is_key(key)).then_some(keys)
}

/// `IDENTIFIER_PATTERN`, for a text without blanks.
fn is_key(text: &str) -> bool {
    let quoted = |quote: char| text.len() > 1 && text.starts_with(quote) && text.ends_with(quote) && text.matches(quote).count() == 2;
    if quoted('"') || quoted('\'') {
        return true;
    }
    let mut chars = text.chars();
    let starts = match chars.next() {
        Some('?' | ':' | '-') => chars.next().is_some(),
        Some(first) => !",[]{}#&*!|>'\"%@`".contains(first),
        None => false,
    };
    starts && !text.ends_with(':')
}

fn is_empty(line: &str) -> bool {
    line.chars().all(is_blank)
}

/// `indentText`: the lines after the first at `column`, by what they had more than the least.
fn indented(text: &str, column: usize, is_before_text: bool) -> String {
    let lines: Vec<_> = text.split('\n').collect();
    let [first, rest @ ..] = &lines[..] else { return text.to_owned() };
    if rest.is_empty() {
        return text.to_owned();
    }
    let least = lines.iter().filter(|line| !is_empty(line)).map(|line| indent_of(line)).min().unwrap_or(0);
    let mut result = first.trim_start_matches(is_blank).to_owned();
    for line in rest {
        result.push('\n');
        if !is_empty(line) {
            result += &" ".repeat(column);
            result.extend(line.chars().skip(least));
        }
    }
    if is_before_text && rest.last().is_some_and(|line| is_empty(line)) {
        result += &" ".repeat(column);
    }
    result
}

/// `adjustListItems`: each line an item.
fn as_items(text: &str, column: usize, is_item_empty: bool) -> String {
    let mut lines = text.split('\n');
    let first = lines.next().unwrap_or_default().trim_start_matches(is_blank);
    let first = if is_item_empty { first.strip_prefix("- ").unwrap_or(first).trim_start() } else { first };
    let rest = lines.map(|line| {
        let text = line.trim_start_matches(is_blank);
        match text {
            "" => String::new(),
            _ if text.starts_with("- ") => format!("{}{text}", " ".repeat(column)),
            _ => format!("{}- {text}", " ".repeat(column)),
        }
    });
    std::iter::once(first.to_owned()).chain(rest).collect::<Vec<_>>().join("\n")
}

impl Code<'_> {
    /// `preprocessOnPaste`.
    pub fn pasted_in_yaml(&self, selection: &Range<usize>, text: &str) -> Edit {
        let plain = |text: String| {
            let caret = text.chars().count();
            Edit::new(selection.clone(), text, caret)
        };
        let caret = selection.start;
        let start = self.line_start(caret);
        let column = caret - start;
        if self.is_quoted_in_yaml(caret) {
            return plain(text.to_owned());
        }
        let text_column = self.block_text_column(caret);
        if selection.is_empty()
            && self.settings.yaml_keys_on_paste
            && text_column.is_none()
            && let Some(edit) = key_sequence(text).and_then(|keys| self.pasted_keys(caret, &keys))
        {
            return edit;
        }
        if column == 0 {
            return plain(text.to_owned());
        }
        let is_before_text = !is_empty(&self.document.text(selection.end, self.line_end_offset(selection.end)));
        let before = self.document.text(start, caret);
        if is_empty(&before) {
            return plain(indented(text, column, is_before_text));
        }
        // IntelliJ leaves these to its formatter.
        if let Some(column) = text_column {
            return plain(indented(text, column, false));
        }
        let Some(hyphen) = Line::read(&before).hyphens.first().copied() else { return plain(text.to_owned()) };
        if text.split('\n').next().is_some_and(|first| first.trim().ends_with(':')) {
            return plain(indented(text, column, is_before_text));
        }
        let line = self.document.text(start, self.line_end_offset(caret));
        plain(as_items(text, hyphen, line.trim() == "-"))
    }

    /// The mapping with its keys at `column` that the line which starts at `start` is in or beside.
    fn mapping_around(&self, start: usize, column: usize) -> Option<Mapping> {
        let line_at = |start: usize| (start, self.document.text(start, self.line_end_offset(start)));
        let is_skipped = |line: &str| is_empty(line) || line.trim_start().starts_with('#');
        let is_in = |line: &str| is_skipped(line) || indent_of(line) >= column;
        let is_first = |line: &str| indent_of(line) < column && Line::read(line).key == Some(column);
        let own = line_at(start);
        let mut lines = Vec::new();
        let mut at = start;
        let mut is_whole = is_first(&own.1);
        while !is_whole && let Some(end) = at.checked_sub(1) {
            at = self.line_start(end);
            let line = line_at(at);
            is_whole = is_first(&line.1);
            if !is_whole && !is_in(&line.1) {
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        if !is_in(&own.1) && !is_first(&own.1) {
            return None;
        }
        let mut end = start + own.1.chars().count();
        lines.push(own);
        while end < self.document.len_chars() {
            let line = line_at(self.line_start(end) + self.document.rope().line(self.document.position_of(end).0).len_chars());
            if !is_in(&line.1) || line.0 <= end {
                break;
            }
            end = line.0 + line.1.chars().count();
            lines.push(line);
        }
        lines.iter().any(|(_, line)| Line::read(line).key == Some(column)).then_some(Mapping { lines, column })
    }

    /// `tryToPasteAsKeySequence`: `one.two` becomes a key in a key, in the mapping there or as the value of the key above.
    fn pasted_keys(&self, caret: usize, keys: &[&str]) -> Option<Edit> {
        let start = self.line_start(caret);
        let column = caret - start;
        let before = self.document.text(start, caret);
        if !before.chars().all(|c| is_blank(c) || c == '-') || self.open_around(caret).is_some() {
            return None;
        }
        if let Some(edit) = self.mapping_around(start, column).and_then(|mapping| self.added_keys(&mapping, caret, keys)) {
            return Some(edit);
        }
        let above = self.lines_above(start).next().map(|(_, line)| Line::read(&line))?;
        let is_value = is_empty(&before) && self.at(caret).is_none_or(char::is_whitespace);
        (is_value && above.is_empty_key() && above.key? < column).then(|| {
            let text = chained(keys, column);
            let length = text.chars().count();
            Edit::new(caret..caret, text, length)
        })
    }

    /// `getOrCreateKeySequence`, with what is new as near to the caret as it can be.
    fn added_keys(&self, mapping: &Mapping, caret: usize, keys: &[&str]) -> Option<Edit> {
        let [key, rest @ ..] = keys else { return None };
        let column = mapping.column;
        if let Some((index, line)) = mapping.find(key) {
            let (start, _) = mapping.lines[index];
            if rest.is_empty() {
                let end = start + line.colon? + 1;
                return Some(Edit::new(end..end, String::new(), 0));
            }
            let is_filled = |(_, text): &&(usize, String)| !is_empty(text) && !text.trim_start().starts_with('#');
            let (first, text) = mapping.lines[index + 1..].iter().find(is_filled)?;
            let inner = Line::read(text);
            let column = inner.key.filter(|key| *key > column && inner.hyphens.is_empty() && line.is_empty_key())?;
            return self.added_keys(&self.mapping_around(*first, column)?, caret, rest);
        }
        let is_key = |(_, text): &&(usize, String)| Line::read(text).key == Some(column);
        let is_text = |(_, text): &&(usize, String)| !is_empty(text);
        let first = mapping.lines.iter().find(is_key)?.0 + column;
        let last = mapping.lines.iter().rfind(is_text).map(|(start, text)| start + text.trim_end().chars().count())?;
        let new = chained(keys, column);
        let length = new.chars().count();
        let indent = " ".repeat(column);
        let start = self.line_start(caret);
        let end = self.line_end_offset(caret);
        let is_here = mapping.lines.iter().any(|(line, _)| *line == start);
        Some(if is_here && self.skip_blanks(start) >= end {
            Edit::new(start..end, indent + &new, column + length)
        } else if caret <= first {
            Edit::new(first..first, format!("{new}\n{indent}"), length)
        } else if is_here && caret < last && self.skip_blanks(start) == caret {
            Edit::new(caret..caret, format!("{new}\n{indent}"), length)
        } else {
            Edit::new(last..last, format!("\n{indent}{new}"), length + column + 1)
        })
    }

    /// `preprocessOnCopy`: the first of several lines comes with the indentation it was selected without.
    pub fn copied_from_yaml(&self, selection: &Range<usize>) -> Option<String> {
        let start = self.line_start(selection.start);
        let before = self.document.text(start, selection.start);
        if !self.is_yaml() || before.is_empty() || selection.end <= self.line_end_offset(selection.start) {
            return None;
        }
        let starts_part = is_empty(&before) || Line::read(&before).hyphens.last().is_some_and(|_| before.trim_end().ends_with('-'));
        let text = self.document.text(selection.start, selection.end);
        let column = before.chars().count();
        let own = column + indent_of(&text);
        let is_in = |line: &str| is_empty(line) || line.trim_start().starts_with('#') || indent_of(line) >= own;
        (starts_part && text.split('\n').skip(1).all(is_in)).then(|| " ".repeat(column) + &text)
    }
}
