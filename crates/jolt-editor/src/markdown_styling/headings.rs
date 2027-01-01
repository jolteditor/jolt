//! Headings of each level, and text (`SetHeaderLevelImpl`).

use super::emphasis::line_range;
use super::tree::{Kind, Node, Tree};
use super::{Draft, State};
use crate::Document;
use std::ops::Range;

/// `findParent`: the heading, or the paragraph of one line, that a selection is in.
fn around<'a>(document: &Document, tree: &'a Tree, selection: &Range<usize>) -> Option<&'a Node> {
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
    let line = |at: usize| document.position_of(at).0;
    (node.kind != Kind::Paragraph || line(node.range.start) == line(node.range.end)).then_some(node)
}

fn heading<'a>(tree: &'a Tree, node: &Node) -> Option<(&'a Node, u8)> {
    let last = node.range.end.max(node.range.start + 1) - 1;
    let heading = tree.around(node.range.start, last, |kind| matches!(kind, Kind::Heading(_)))?;
    if let Kind::Heading(level) = heading.kind { Some((heading, level)) } else { None }
}

/// The level that each selection is at, 0 for text; none if they differ.
pub fn level(document: &Document, tree: &Tree, selections: &[Range<usize>]) -> Option<u8> {
    let level =
        |selection: &Range<usize>| around(document, tree, selection).and_then(|node| heading(tree, node)).map_or(0, |(_, level)| level);
    let first = level(selections.first()?);
    selections.iter().all(|selection| level(selection) == first).then_some(first)
}

/// `SetHeaderLevelAction.update`: not where a selection has several lines.
pub fn state(document: &Document, tree: &Tree, selections: &[Range<usize>], wanted: u8) -> State {
    let line = |at: usize| document.position_of(at).0;
    let level = level(document, tree, selections);
    let has_lines = selections.iter().any(|selection| line(selection.start) != line(selection.end));
    State { enabled: level.is_some() && !has_lines, on: level == Some(wanted) }
}

/// `setSelected`
pub fn set(draft: &mut Draft, caret: usize, wanted: u8) {
    let tree = Tree::parse(&draft.document.contents());
    let document = draft.document.clone();
    let selection = draft.selection(caret);
    let signs = "#".repeat(wanted.into());
    let Some(node) = around(&document, &tree, &selection) else { return raw_line(draft, &document, selection, &signs) };
    match heading(&tree, node) {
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
fn raw_line(draft: &mut Draft, document: &Document, selection: Range<usize>, signs: &str) {
    let line = document.position_of(selection.start).0;
    if line != document.position_of(selection.end).0 {
        return;
    }
    let (start, end) = line_range(document, line);
    let is_empty = |line: usize| document.line(line).trim().is_empty();
    if line + 1 < document.line_count() && !is_empty(line + 1) {
        draft.replace(end..end, "\n");
    }
    draft.replace(start..start, &format!("{signs} "));
    if line > 0 && !is_empty(line - 1) {
        draft.replace(start..start, "\n");
    }
}
