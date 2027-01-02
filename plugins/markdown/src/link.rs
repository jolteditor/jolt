// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/MarkdownCreateLinkAction.kt
use super::{Placement, Proposal, Replacement, Snapshot, Span};
use jolt_markdown::{
    State, address,
    tree::{Kind, Node, Tree},
};
use std::ops::Range;

pub const ID: &str = "Markdown.Styling.CreateLink";

fn around<'a>(tree: &'a Tree, range: &Range<usize>) -> Option<&'a Node> {
    tree.around(range.start, range.start, |kind| kind == Kind::InlineLink)
        .filter(|node| if range.is_empty() { range.start > node.range.start } else { range.end <= node.range.end })
}

pub fn state(tree: &Tree, ranges: &[Range<usize>]) -> State {
    let count = ranges.iter().filter(|r| around(tree, r).is_some()).count();
    State { enabled: count == 0 || count == ranges.len(), on: count == ranges.len() }
}

pub(super) fn toggle(doc: &Snapshot, selection: Range<usize>, on: bool, copied: Option<&str>) -> Proposal {
    let tree = doc.tree();
    let byte = |at| tree.char_to_byte(at) as u32;
    let mut result = Proposal { extend_start: false, revision: doc.revision, advance: 0, edits: Vec::new(), placement: None };
    let (range, text, start, end) = if on {
        let selected: String = tree.text[selection.clone()].iter().collect();
        if let Some(url) = address(&selected) {
            (selection, format!("[]({url})"), 1, 1)
        } else {
            let url = copied.unwrap_or_default();
            let at = selected.len() as u32 + 3;
            (selection, format!("[{selected}]({url})"), at, at + url.len() as u32)
        }
    } else {
        // An earlier caret may already have unwrapped this link.
        let Some(node) = around(tree, &selection) else { return result };
        let label = tree
            .nodes
            .iter()
            .find(|n| n.kind == Kind::LinkText && n.range.start == node.range.start)
            .map_or(node.range.start..node.range.start, |n| n.range.start + 1..n.range.end - 1);
        let place = |at: usize| byte(at.clamp(label.start, label.end)) - byte(label.start);
        (node.range.clone(), tree.text[label.clone()].iter().collect(), place(selection.start), place(selection.end))
    };
    result.edits.push(Replacement { range: Span { start: byte(range.start), end: byte(range.end) }, text });
    result.placement = Some(Placement { selection: Span { start, end }, caret: (on || start == end).then_some(start) });
    result
}
