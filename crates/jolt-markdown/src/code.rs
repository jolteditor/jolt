// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/at/MarkdownAtPathLexer.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/testlink/TestLinkSequentialParser.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/MarkdownActionUtil.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/BaseToggleStateAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListActionGroup.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/MarkdownCreateLinkAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelImpl.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleBoldAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleCodeSpanAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleItalicAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleStrikethroughAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/floating/MarkdownFloatingToolbar.kt

use super::{Changes, Kind, Style, Tree, backticks};
use std::ops::Range;
const BLANKS: [char; 3] = [' ', '\t', '\n'];

/// The innermost quote or item that all of a selection is in (`ToggleCodeSpanAction.Container`).
struct Container {
    /// What puts a line into the column of its text.
    prefix: String,
    /// Its first line, and where the text on that starts.
    line: usize,
    content: usize,
    is_quote: bool,
}

impl Container {
    /// `findContainer`
    fn around(lines: &Lines, tree: &Tree, first: usize, last: usize) -> Option<Self> {
        let node = tree.around(first, last, |kind| matches!(kind, Kind::Quote | Kind::Item))?;
        let is_quote = node.kind == Kind::Quote;
        let line = lines.line_of(node.range.start);
        let (start, end) = lines.0[line];
        let blanks = |at: usize| at + tree.text[at..end].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        let mut content = blanks(node.range.start);
        if is_quote {
            content = (content + 1).min(end);
            content += usize::from(content < end && tree.text[content] == ' ');
        } else {
            content += tree.text[content..end].iter().take_while(|c| !c.is_whitespace()).count();
            content = blanks(content);
            if content == end {
                return None;
            }
        }
        let column = |c: &char| match c {
            '>' => ">",
            '\t' => "    ",
            _ => " ",
        };
        Some(Self { prefix: tree.text[start..content].iter().map(column).collect(), line, content, is_quote })
    }

    /// `lazyIndentEnd`: what of a line's start to replace with the prefix, if the line lacks that.
    fn lazy_indent(&self, line: &[char]) -> Option<usize> {
        if line.iter().all(|c| BLANKS.contains(c)) {
            return None;
        }
        let indent = line.iter().take_while(|c| matches!(c, ' ' | '\t' | '>')).count();
        let quotes = line[..indent].iter().filter(|c| **c == '>').count();
        if quotes < self.prefix.matches('>').count() {
            return Some(0);
        }
        let width: usize = line[..indent].iter().map(|c| if *c == '\t' { 4 } else { 1 }).sum();
        (!self.is_quote && width < self.prefix.chars().count()).then_some(indent)
    }
}

/// Character ranges excluding LF, CR and CRLF terminators.
struct Lines(Vec<(usize, usize)>);
impl Lines {
    fn new(text: &[char]) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for (i, &c) in text.iter().enumerate() {
            if c == '\r' || c == '\n' {
                if c != '\n' || i == 0 || text[i - 1] != '\r' {
                    lines.push((start, i));
                }
                start = i + 1;
            }
        }
        lines.push((start, text.len()));
        Self(lines)
    }
    fn line_of(&self, at: usize) -> usize {
        self.0.partition_point(|&(start, _)| start <= at) - 1
    }
}
/// `LINE_MARKERS`: whether there is only the indent, signs of quotes, and the marker of an item or a task.
fn is_line_start(text: &[char]) -> bool {
    let text: String = text.iter().collect();
    let rest = text.trim_start_matches([' ', '\t', '>']);
    let blank = |text: &str| text.starts_with([' ', '\t']);
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let after = match digits {
        0 => rest.strip_prefix(['-', '*', '+']),
        1..=9 => rest[digits..].strip_prefix(['.', ')']),
        _ => None,
    };
    let Some(after) = after.filter(|after| blank(after)) else { return rest.is_empty() };
    let after = after.trim_start_matches([' ', '\t']);
    let task = after.strip_prefix('[').and_then(|after| after.strip_prefix([' ', 'x', 'X'])).and_then(|after| after.strip_prefix(']'));
    after.is_empty() || task.is_some_and(|after| blank(after) && after.trim_start_matches([' ', '\t']).is_empty())
}

/// `ToggleCodeSpanAction.addEmphasisToSelection`: whole lines get fences.
pub(super) fn add_code(draft: &mut Changes, tree: &Tree, selection: Range<usize>) {
    let text = &tree.text;
    let Range { mut start, mut end } = selection.clone();
    let blanks = text[start..end].iter().take_while(|c| BLANKS.contains(c)).count();
    if start + blanks == end {
        return Style::Code.add(draft, text, selection);
    }
    let first = start + blanks;
    let last = end - 1 - text[start..end].iter().rev().take_while(|c| BLANKS.contains(c)).count();
    let lines = Lines::new(text);
    let line_of = |offset: usize| lines.line_of(offset);
    if text[start..first].contains(&'\n') {
        start = lines.0[line_of(first)].0;
    }
    let last_line = line_of(last);
    let last_line_end = lines.0[last_line].1;
    let mut has_final_break = false;
    if text[last + 1..end].contains(&'\n') {
        if end == last_line_end + 1 {
            has_final_break = true;
        } else {
            end = last_line_end;
        }
    }
    let first_line = line_of(start);
    let ends_line = has_final_break || end == last_line_end;
    let inline = start..if has_final_break { end - 1 } else { end };
    if first_line == last_line && !ends_line {
        return Style::Code.add(draft, text, inline);
    }
    let container = Container::around(&lines, tree, first, last);
    let prefix = container.as_ref().map_or("", |container| &container.prefix);
    let first_line_start = lines.0[first_line].0;
    let content = container.as_ref().map_or(first_line_start, |container| container.content);
    let after_marker = container.as_ref().is_some_and(|container| {
        container.line == first_line && !text[first_line_start..content].iter().copied().eq(container.prefix.chars())
    });
    let starts_line = if after_marker { start <= content } else { is_line_start(&text[first_line_start..start]) };
    if first_line == last_line && !starts_line {
        return Style::Code.add(draft, text, inline);
    }
    let sign = backticks(&text[start..end], 3);
    let fence = format!("{prefix}{sign}");
    if has_final_break {
        draft.replace(end..end, &format!("{fence}\n"));
    } else {
        let rest = if ends_line { String::new() } else { format!("\n{prefix}") };
        draft.replace(end..end, &format!("\n{fence}{rest}"));
    }
    if let Some(container) = &container {
        let from = if starts_line && !after_marker { first_line } else { first_line + 1 };
        for line in (from..=last_line).rev() {
            let (line_start, line_end) = lines.0[line];
            if let Some(indent) = container.lazy_indent(&text[line_start..line_end]) {
                draft.replace(line_start..line_start + indent, prefix);
            }
        }
    }
    if !starts_line {
        draft.replace(start..start, &format!("\n{fence}\n{prefix}"));
    } else if after_marker {
        draft.replace(content..content, &format!("{sign}\n{prefix}"));
    } else {
        draft.replace(first_line_start..first_line_start, &format!("{fence}\n"));
    }
}
