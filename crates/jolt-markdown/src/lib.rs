// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownLinkEditingUtil.kt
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

//! Bold, italic, struck through text and code (`BaseToggleStateAction`).

use std::ops::Range;

pub mod blocks;
pub use ropey::Rope;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullets,
    Numbers,
    Tasks,
}

pub const KINDS: [ListKind; 3] = [ListKind::Bullets, ListKind::Numbers, ListKind::Tasks];

pub const LIST_IDS: [&str; 3] = ["Markdown.List.0", "Markdown.List.1", "Markdown.List.2"];
pub const LEVEL_IDS: [&str; 7] = [
    "Markdown.Level.0",
    "Markdown.Level.1",
    "Markdown.Level.2",
    "Markdown.Level.3",
    "Markdown.Level.4",
    "Markdown.Level.5",
    "Markdown.Level.6",
];
mod code;
pub mod tree;
use tree::{Kind, Node, Tree};
/// Whether something can be done now, and whether it is what the text already has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub enabled: bool,
    pub on: bool,
}

impl State {
    pub const DISABLED: Self = Self { enabled: false, on: false };
}

/// Replacements run right to left in the input text. An empty selection
/// advances between the two inserted delimiters.
#[derive(Default)]
pub struct Changes {
    pub extend_start: bool,
    pub edits: Vec<(Range<usize>, String)>,
    pub advance: usize,
}
impl Changes {
    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        self.edits.push((range, text.to_owned()));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strikethrough,
    Code,
}

impl Style {
    /// The formatting actions shared by the client adapter and component.
    pub const ACTIONS: [(Self, &'static str); 4] = [
        (Self::Bold, "org.intellij.plugins.markdown.ui.actions.styling.ToggleBoldAction"),
        (Self::Italic, "org.intellij.plugins.markdown.ui.actions.styling.ToggleItalicAction"),
        (Self::Strikethrough, "org.intellij.plugins.markdown.ui.actions.styling.ToggleStrikethroughAction"),
        (Self::Code, "org.intellij.plugins.markdown.ui.actions.styling.ToggleCodeSpanAction"),
    ];
    pub fn from_action(id: &str) -> Option<Self> {
        Self::ACTIONS.iter().find(|(_, action)| *action == id).map(|(style, _)| *style)
    }

    fn kind(self) -> Kind {
        match self {
            Self::Bold => Kind::Strong,
            Self::Italic => Kind::Emphasis,
            Self::Strikethrough => Kind::Strikethrough,
            Self::Code => Kind::CodeSpan,
        }
    }

    /// `getBoundString`, with the emphasis style that IntelliJ starts with.
    fn sign(self, text: &[char]) -> String {
        match self {
            Self::Bold => "**".into(),
            Self::Italic => "*".into(),
            Self::Strikethrough => "~~".into(),
            Self::Code => backticks(text, 1),
        }
    }

    /// `getFormattingRange`: without the blanks at its ends, but for code.
    fn trimmed(self, text: &[char], range: Range<usize>) -> Range<usize> {
        if self == Self::Code { range } else { trimmed(text, range) }
    }

    /// `elementsToProhibit`: nothing in these gets a style, unless it is their own.
    fn is_kept_out_of(self, kind: Kind) -> bool {
        kind != self.kind() && (kind.is_link() || matches!(kind, Kind::Fence | Kind::CodeSpan))
    }

    /// `isSelected`, and whether it can be performed.
    pub fn state(self, tree: &Tree, selections: &[Range<usize>]) -> State {
        let is_off = |selection: &Range<usize>| {
            let (first, last) = (tree.leaf(selection.start), tree.leaf(selection.end));
            self.crosses(tree, selection.clone()) || tree.around(first, last, |kind| self.is_kept_out_of(kind)).is_some()
        };
        if tree.text.is_empty() {
            return State { enabled: true, on: false };
        }
        if selections.iter().any(is_off) {
            return State::DISABLED;
        }
        let has_style = |range: &Range<usize>| self.around(tree, range.clone()).is_some();
        let cells: Option<Vec<_>> = selections.iter().map(|selection| cells(tree, selection)).collect();
        if let Some(cells) = cells {
            let cells: Vec<_> = cells.into_iter().flatten().collect();
            return State { enabled: true, on: !cells.is_empty() && cells.iter().all(has_style) };
        }
        let with = selections.iter().filter(|selection| has_style(selection)).count();
        State { enabled: with == 0 || with == selections.len(), on: with == selections.len() }
    }

    /// `findFormattingParent`: the part with this style that a range is in, or that all of its text is in.
    fn around(self, tree: &Tree, range: Range<usize>) -> Option<&Node> {
        let range = self.trimmed(&tree.text, range);
        let first = tree.leaf(range.start);
        let last = if range.is_empty() { first } else { range.end - 1 };
        if let Some(node) = tree.around(first, last, |kind| kind == self.kind()) {
            return Some(node);
        }
        tree.around(first, last, |_| true).filter(|_| !range.is_empty())?;
        let content = content_in(tree, range.clone())?;
        tree.nodes.iter().find(|node| node.kind == self.kind() && node.contains(content.start) && node.contains(content.end - 1))
    }

    /// `selectionCrossesFormatting`: whether a range starts or ends inside something without being all in it.
    fn crosses(self, tree: &Tree, range: Range<usize>) -> bool {
        let range = self.trimmed(&tree.text, range);
        let is_in = |outer: &Range<usize>, inner: &Range<usize>| outer.start <= inner.start && inner.end <= outer.end;
        // `isCrossedBySelection`
        let crosses = |node: &Node| {
            if is_in(&range, &node.range) {
                return false;
            }
            if node.kind == self.kind() {
                let covers = || content_in(tree, node.range.clone()).is_some_and(|content| is_in(&range, &content));
                return !is_in(&node.content(), &range) && !(is_in(&node.range, &range) && covers());
            }
            let is_emphasis = matches!(node.kind, Kind::Strong | Kind::Emphasis | Kind::Strikethrough);
            self.is_kept_out_of(node.kind) || is_emphasis && !is_in(&node.content(), &range)
        };
        !range.is_empty() && tree.nodes.iter().any(|node| (node.contains(range.start) || node.contains(range.end - 1)) && crosses(node))
    }

    /// `processCaret`
    pub fn toggle(self, tree: &Tree, selection: Range<usize>, on: bool) -> Changes {
        let mut changes = Changes::default();
        let draft = &mut changes;
        if let Some(cells) = cells(tree, &selection) {
            let removes = !on || (!cells.is_empty() && cells.iter().all(|cell| self.around(tree, cell.clone()).is_some()));
            for cell in cells.into_iter().rev() {
                match self.around(tree, cell.clone()) {
                    Some(node) if removes => self.remove(draft, tree, cell, node),
                    None if !removes => self.add(draft, &tree.text, cell),
                    _ => {}
                }
            }
            return changes;
        }
        match self.around(tree, selection.clone()) {
            Some(node) => self.remove(draft, tree, selection, node),
            None if on && self == Self::Code => code::add_code(draft, tree, selection),
            None if on => self.add(draft, &tree.text, selection),
            None => {}
        }
        changes
    }

    /// `removeEmphasisFromSelection`
    fn remove(self, draft: &mut Changes, tree: &Tree, selection: Range<usize>, node: &Node) {
        let text = &tree.text;
        let node_range = node.range.clone();
        let length = if self == Self::Code { tree.run(node_range.start, '`') } else { node.sign };
        let sign: String = text[node_range.start..node_range.start + length].iter().collect();
        let is_content = node_range.start + length == selection.start && node_range.end - length == selection.end;
        let covers =
            || content_in(tree, node_range.clone()).is_some_and(|content| selection.start <= content.start && content.end <= selection.end);
        if is_content || covers() {
            draft.replace(node_range.end - length..node_range.end, "");
            draft.replace(node_range.start..node_range.start + length, "");
            return;
        }
        let Range { start: mut from, end: mut to } = selection;
        if self != Self::Code {
            while from > node_range.start + length && text[from - 1].is_whitespace() {
                from -= 1;
            }
            while to + length < node_range.end && text[to].is_whitespace() {
                to += 1;
            }
        }
        if to + length == node_range.end {
            draft.replace(to..node_range.end, "");
        } else {
            draft.replace(to..to, &sign);
        }
        if from == node_range.start + length {
            draft.replace(node_range.start..from, "");
        } else {
            draft.replace(from..from, &sign);
        }
    }

    /// `addEmphasisToSelection`
    fn add(self, draft: &mut Changes, text: &[char], selection: Range<usize>) {
        let trimmed = self.trimmed(text, selection.clone());
        let range = if trimmed.is_empty() { selection.clone() } else { trimmed };
        let sign = self.sign(&text[range.clone()]);
        draft.replace(range.end..range.end, &sign);
        draft.replace(range.start..range.start, &sign);
        if selection.is_empty() {
            draft.advance = sign.chars().count();
        }
    }
}

fn trimmed(text: &[char], range: Range<usize>) -> Range<usize> {
    let part = &text[range.clone()];
    let start = range.start + part.iter().take_while(|c| c.is_whitespace()).count();
    let end = range.end - part.iter().rev().take_while(|c| c.is_whitespace()).count();
    if start < end { start..end } else { start..start }
}

/// From the first to the last character in a range that isn't a sign.
fn content_in(tree: &Tree, range: Range<usize>) -> Option<Range<usize>> {
    let start = range.clone().find(|at| tree.is_content(*at))?;
    Some(start..range.rev().find(|at| tree.is_content(*at))? + 1)
}

/// `getTableSelection`: the texts of the cells that are selected in a table, or nothing when the selection isn't all in one.
fn cells(tree: &Tree, selection: &Range<usize>) -> Option<Vec<Range<usize>>> {
    if selection.is_empty() {
        return None;
    }
    let first = tree.leaf(selection.start);
    let table = tree.around(first, first, |kind| kind == Kind::Table)?;
    if selection.end > table.range.end {
        return None;
    }
    let cells = tree.nodes.iter().filter(|node| node.kind == Kind::Cell && table.contains(node.range.start));
    let selected = cells.filter_map(|cell| {
        let (start, end) = (cell.range.start.max(selection.start), cell.range.end.min(selection.end));
        (start < end).then(|| trimmed(&tree.text, start..end)).filter(|range| !range.is_empty())
    });
    Some(selected.collect())
}

/// `backtickDelimiter`: more of them than follow each other in a text.
fn backticks(text: &[char], least: usize) -> String {
    let longest = text.split(|c| *c != '`').map(<[char]>::len).max().unwrap_or(0);
    "`".repeat(least.max(longest + 1))
}

/// `getLinkDestination`. IntelliJ takes any text with a colon for an address, such as `std::vec`.
pub fn address(text: &str) -> Option<&str> {
    let text = text.trim();
    let (scheme, rest) = text.split_once(':')?;
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let is_address = rest.strip_prefix("//").is_some_and(|rest| !rest.is_empty()) || scheme == "mailto" && rest.contains('@');
    (is_scheme && is_address && !text.contains(char::is_whitespace)).then_some(text)
}
