//! Bold, italic, struck through text and code (`BaseToggleStateAction`).

use std::ops::Range;

use super::tree::{Kind, Node, Tree};
use super::{Draft, State};
use crate::Document;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strikethrough,
    Code,
}

const BLANKS: [char; 3] = [' ', '\t', '\n'];

impl Style {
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
    pub fn toggle(self, draft: &mut Draft, caret: usize, on: bool) {
        let tree = Tree::of(&draft.document);
        let selection = draft.selection(caret);
        if let Some(cells) = cells(&tree, &selection) {
            let removes = !on || (!cells.is_empty() && cells.iter().all(|cell| self.around(&tree, cell.clone()).is_some()));
            for cell in cells.into_iter().rev() {
                match self.around(&tree, cell.clone()) {
                    Some(node) if removes => self.remove(draft, &tree, cell, node),
                    None if !removes => self.add(draft, caret, cell),
                    _ => {}
                }
            }
            return;
        }
        match self.around(&tree, selection.clone()) {
            Some(node) => self.remove(draft, &tree, selection, node),
            None if on && self == Self::Code => add_code(draft, &tree, caret, selection),
            None if on => self.add(draft, caret, selection),
            None => {}
        }
    }

    /// `removeEmphasisFromSelection`
    fn remove(self, draft: &mut Draft, tree: &Tree, selection: Range<usize>, node: &Node) {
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
    fn add(self, draft: &mut Draft, caret: usize, selection: Range<usize>) {
        let text = draft.chars();
        let trimmed = self.trimmed(&text, selection.clone());
        let range = if trimmed.is_empty() { selection.clone() } else { trimmed };
        let sign = self.sign(&text[range.clone()]);
        draft.replace(range.end..range.end, &sign);
        draft.replace(range.start..range.start, &sign);
        if selection.is_empty() {
            draft.move_caret(caret, draft.carets[caret].caret + sign.chars().count());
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
        return Style::Code.add(draft, caret, selection);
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
        return Style::Code.add(draft, caret, inline);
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
        return Style::Code.add(draft, caret, inline);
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
