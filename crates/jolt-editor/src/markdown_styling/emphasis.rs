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

use super::{Draft, Kind, Style, Tree};
use crate::Document;
use jolt_markdown::{Changes, backticks};
use std::ops::Range;
const BLANKS: [char; 3] = [' ', '\t', '\n'];

fn apply(draft: &mut Draft, caret: usize, changes: Changes) {
    for (range, text) in changes.edits {
        draft.replace(range, &text);
    }
    if changes.advance > 0 {
        draft.move_caret(caret, draft.carets[caret].caret + changes.advance);
    }
}
pub(super) fn toggle(style: Style, draft: &mut Draft, caret: usize, on: bool) {
    let tree = Tree::parse(&draft.document.contents());
    let selection = draft.selection(caret);
    match style.toggle(&tree, selection.clone(), on) {
        Some(changes) => apply(draft, caret, changes),
        None => add_code(draft, &tree, caret, selection),
    }
}
fn inline_code(draft: &mut Draft, caret: usize, selection: Range<usize>) {
    let mut changes = Changes::default();
    Style::Code.add(&mut changes, &draft.chars(), selection);
    apply(draft, caret, changes);
}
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
    fn around(document: &Document, tree: &Tree, first: usize, last: usize) -> Option<Self> {
        let node = tree.around(first, last, |kind| matches!(kind, Kind::Quote | Kind::Item))?;
        let is_quote = node.kind == Kind::Quote;
        let line = document.position_of(node.range.start).0;
        let (start, end) = line_range(document, line);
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

/// Where a line starts, and where it ends without its break.
pub(super) fn line_range(document: &Document, line: usize) -> (usize, usize) {
    let start = document.char_index(line, 0);
    (start, start + document.line_len(line))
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
fn add_code(draft: &mut Draft, tree: &Tree, caret: usize, selection: Range<usize>) {
    let text = &tree.text;
    let Range { mut start, mut end } = selection.clone();
    let blanks = text[start..end].iter().take_while(|c| BLANKS.contains(c)).count();
    if start + blanks == end {
        return inline_code(draft, caret, selection);
    }
    let first = start + blanks;
    let last = end - 1 - text[start..end].iter().rev().take_while(|c| BLANKS.contains(c)).count();
    let document = draft.document.clone();
    let line_of = |offset: usize| document.position_of(offset).0;
    if text[start..first].contains(&'\n') {
        start = line_range(&document, line_of(first)).0;
    }
    let last_line = line_of(last);
    let last_line_end = line_range(&document, last_line).1;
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
        return inline_code(draft, caret, inline);
    }
    let container = Container::around(&document, tree, first, last);
    let prefix = container.as_ref().map_or("", |container| &container.prefix);
    let first_line_start = line_range(&document, first_line).0;
    let content = container.as_ref().map_or(first_line_start, |container| container.content);
    let after_marker = container.as_ref().is_some_and(|container| {
        container.line == first_line && !text[first_line_start..content].iter().copied().eq(container.prefix.chars())
    });
    let starts_line = if after_marker { start <= content } else { is_line_start(&text[first_line_start..start]) };
    if first_line == last_line && !starts_line {
        return inline_code(draft, caret, inline);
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
            let (line_start, line_end) = line_range(&document, line);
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
