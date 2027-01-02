// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelImpl.kt

//! Headings of each level, and text (`SetHeaderLevelImpl`).

use super::{Document, line_range};
use jolt_markdown::tree::{Kind, Node, Tree};
use jolt_markdown::{Changes, State};
use std::ops::Range;

/// `findParent`: the heading, or the paragraph of one line, that a selection is in.
fn around<'a>(rope: &jolt_markdown::Rope, tree: &'a Tree, selection: &Range<usize>) -> Option<&'a Node> {
    if tree.text.is_empty() {
        return None;
    }
    let (mut first, mut last) = (tree.leaf(selection.start), tree.leaf(selection.end));
    // `nextVisibleLeaf`, `prevVisibleLeaf`
    if tree.text[first] == '\n' {
        first += tree.text[first..].iter().position(|c| !c.is_whitespace())?;
    }
    if tree.text[last] == '\n' {
        last = tree.text[..last].iter().rposition(|c| !c.is_whitespace())?;
    }
    if first > last {
        return None;
    }
    let node = tree.around(first, last, |kind| matches!(kind, Kind::Heading(_) | Kind::Paragraph | Kind::LinkText))?;
    let line = |at: usize| rope.char_to_line(at);
    (node.kind != Kind::Paragraph || line(node.range.start) == line(node.range.end)).then_some(node)
}

fn heading<'a>(tree: &'a Tree, node: &Node) -> Option<(&'a Node, u8)> {
    let last = node.range.end.max(node.range.start + 1) - 1;
    let heading = tree.around(node.range.start, last, |kind| matches!(kind, Kind::Heading(_)))?;
    if let Kind::Heading(level) = heading.kind { Some((heading, level)) } else { None }
}

/// The level that each selection is at, 0 for text; none if they differ.
fn level(rope: &jolt_markdown::Rope, tree: &Tree, selections: &[Range<usize>]) -> Option<u8> {
    let level = |selection: &Range<usize>| around(rope, tree, selection).and_then(|node| heading(tree, node)).map_or(0, |(_, level)| level);
    let first = level(selections.first()?);
    selections.iter().skip(1).all(|selection| level(selection) == first).then_some(first)
}

/// `SetHeaderLevelAction.update`: not where a selection has several lines.
pub fn states(rope: &jolt_markdown::Rope, tree: &Tree, selections: &[Range<usize>]) -> [State; 7] {
    let line = |at: usize| rope.char_to_line(at);
    let level = level(rope, tree, selections);
    let has_lines = selections.iter().any(|selection| line(selection.start) != line(selection.end));
    std::array::from_fn(|wanted| State { enabled: level.is_some() && !has_lines, on: level == Some(wanted as u8) })
}

/// `setSelected`
pub fn set(draft: &mut Changes, document: &Document, tree: &Tree, selection: Range<usize>, wanted: u8) {
    let signs = "#".repeat(wanted.into());
    let Some(node) = around(&document.rope, tree, &selection) else { return raw_line(draft, document, selection, &signs) };
    match heading(tree, node) {
        Some((heading, level)) => {
            // `getHeaderText`
            let Some(text) = heading.text.clone() else { return };
            let text = document.text(text.start, text.end);
            if wanted == 0 {
                draft.replace(heading.range.clone(), &text);
            } else if level != wanted {
                draft.replace(heading.range.clone(), &format!("{signs} {text}"));
            }
        }
        None if wanted > 0 => {
            let text = document.text(node.range.start, node.range.end);
            draft.replace(node.range.clone(), &format!("{signs} {text}"));
        }
        None => {}
    }
}

/// `tryToCreateHeaderFromRawLine`: a line of a longer paragraph, which gets blank lines around it.
fn raw_line(draft: &mut Changes, document: &Document, selection: Range<usize>, signs: &str) {
    let line = document.rope.char_to_line(selection.start);
    if line != document.rope.char_to_line(selection.end) {
        return;
    }
    let (start, end) = line_range(document, line);
    let is_empty = |line: usize| document.line(line).trim().is_empty();
    if line + 1 < document.rope.len_lines() && !is_empty(line + 1) {
        draft.replace(end..end, "\n");
    }
    draft.replace(start..start, &format!("{signs} "));
    if line > 0 && !is_empty(line - 1) {
        draft.replace(start..start, "\n");
    }
}
