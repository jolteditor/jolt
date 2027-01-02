// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListActionGroup.kt

//! Lists from lines of text and back, and from one kind into another (`CreateOrChangeListActionGroup`).

use std::collections::BTreeMap;
use std::ops::{Range, RangeInclusive};

use super::{Document, line_range};
use jolt_markdown::{
    Changes, ListKind, State,
    blocks::{Blocks, Container, Item},
};

pub(super) trait ListAction {
    fn is_kind_of(self, item: &Item) -> bool;
    fn marker(self, index: usize) -> String;
    fn toggle(self, document: &Document, selection: Range<usize>, on: bool) -> Changes;
    fn create(self, document: &Document, selection: Range<usize>) -> Changes;
    fn converted(self, document: &Document, blocks: &Blocks, list: usize) -> Vec<(Range<usize>, String)>;
}
impl ListAction for ListKind {
    /// `isSameMarker`, without markers that a code style asks for.
    fn is_kind_of(self, item: &Item) -> bool {
        match self {
            Self::Bullets => item.check_box.is_none() && item.number().is_none(),
            Self::Numbers => item.check_box.is_none() && item.number().is_some(),
            Self::Tasks => item.check_box.is_some(),
        }
    }

    /// `createMarkerText`
    fn marker(self, index: usize) -> String {
        match self {
            Self::Bullets => "*".into(),
            Self::Numbers => format!("{}.", index + 1),
            Self::Tasks => format!("{}. [ ]", index + 1),
        }
    }

    /// `setSelected`
    fn toggle(self, document: &Document, selection: Range<usize>, on: bool) -> Changes {
        let line = document.rope.char_to_line(selection.start);
        let last = if selection.is_empty() { selection.start } else { selection.end - 1 };
        let lines = line..=document.rope.char_to_line(last);
        let blocks = Blocks::with_lists(&document.rope, line..lines.end() + 1);
        let edits = match blocks.item(line) {
            None if on => return self.create(document, selection),
            Some(item) if on => self.converted(document, &blocks, blocks.items[item].list),
            Some(item) => Remover::new(document, &blocks, item, lines).edits(),
            None => Vec::new(),
        };
        Changes { edits: edits.into_iter().rev().collect(), ..Default::default() }
    }

    /// `createListFromText`
    fn create(self, document: &Document, selection: Range<usize>) -> Changes {
        let (first, last) = (document.rope.char_to_line(selection.start), document.rope.char_to_line(selection.end));
        let range = line_range(document, first).0..line_range(document, last).1;
        let line = |(index, line): (usize, usize)| {
            let (start, end) = line_range(document, line);
            format!("{} {}", self.marker(index), document.text(start, end))
        };
        let text: Vec<_> = (first..=last).enumerate().map(line).collect();
        Changes { edits: vec![(range, text.join("\n"))], extend_start: true, ..Default::default() }
    }

    /// `replaceList`: the markers of a list's own items. What is in an item moves with its text, which IntelliJ leaves to its
    /// formatter.
    fn converted(self, document: &Document, blocks: &Blocks, list: usize) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        let items = (0..blocks.items.len()).filter(|item| blocks.items[*item].list == list);
        for (index, at) in items.enumerate() {
            let item = &blocks.items[at];
            let offset = document.rope.line_to_char(item.first);
            let sign = match self {
                Self::Bullets => "* ".to_owned(),
                Self::Numbers | Self::Tasks => format!("{}. ", index + 1),
            };
            let (old, new) = (item.end - item.sign, sign.len());
            let task = item.check_box.as_ref().map(|task| offset + task.start..offset + task.end);
            let marker = offset + item.sign..offset + item.end;
            match (self, task) {
                (Self::Tasks, None) => edits.push((marker, format!("{sign}[x] "))),
                (Self::Tasks, Some(_)) => edits.push((marker, sign)),
                (_, None) => edits.push((marker, sign)),
                (_, Some(task)) => edits.extend([(marker, sign), (task, String::new())]),
            }
            let quotes = quotes_around(blocks, at);
            edits.extend((item.first + 1..=item.last).filter_map(|line| {
                let indent = Indent::of(document, line, quotes);
                // One that is further left only continues the text.
                (indent.columns >= old && !indent.is_blank).then(|| indent.moved(new as isize - old as isize)).flatten()
            }));
        }
        edits
    }
}

/// The quotes and items that an item is in, from the outermost.
fn containers_around(blocks: &Blocks, item: usize) -> &[Container] {
    let containers = blocks.line(blocks.items[item].first).map_or(&[][..], |line| &line.containers);
    let depth = blocks.around_item(item).count();
    let items = containers.iter().enumerate().filter(|(_, container)| matches!(container, Container::Item(_)));
    &containers[..items.map(|(at, _)| at).nth(depth - 1).unwrap_or(0)]
}

fn quotes_around(blocks: &Blocks, item: usize) -> usize {
    containers_around(blocks, item).iter().filter(|container| matches!(container, Container::Quote)).count()
}

/// The blanks at a line's start, after the signs of the quotes that it is in.
struct Indent {
    range: Range<usize>,
    text: Vec<char>,
    columns: usize,
    is_blank: bool,
    tab: usize,
}

impl Indent {
    fn of(document: &Document, line: usize, quotes: usize) -> Self {
        let start = line_range(document, line).0;
        let text: Vec<char> = document.line(line).chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        let blanks = |at: usize| text[at..].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        let mut prefix = 0;
        for _ in 0..quotes {
            let sign = prefix + blanks(prefix);
            if text.get(sign) != Some(&'>') {
                break;
            }
            prefix = sign + 1;
            prefix += usize::from(matches!(text.get(prefix), Some(' ' | '\t')));
        }
        let end = prefix + blanks(prefix);
        let tab = document.tab_size;
        let own = text[prefix..end].to_vec();
        let columns = own.iter().fold(0, |columns, c| Self::after(columns, *c, tab));
        Self { range: start + prefix..start + end, columns, is_blank: end == text.len(), text: own, tab }
    }

    fn after(columns: usize, blank: char, tab: usize) -> usize {
        if blank == '\t' { columns + tab - columns % tab } else { columns + 1 }
    }

    /// The change that moves the line by so many columns (`indentRemoval`).
    fn moved(&self, by: isize) -> Option<(Range<usize>, String)> {
        let start = self.range.start;
        if by >= 0 {
            return (by > 0).then(|| (start..start, " ".repeat(by as usize)));
        }
        let wanted = by.unsigned_abs();
        let (mut at, mut columns) = (0, 0);
        while columns < wanted && at < self.text.len() {
            columns = Self::after(columns, self.text[at], self.tab);
            at += 1;
        }
        (at > 0).then(|| (start..start + at, " ".repeat(columns.saturating_sub(wanted))))
    }
}

/// `ListMarkerRemover`: takes the markers from the items that have a selected line of their own. Their text joins what is before
/// them, and the lists in them move a level up. The other items keep their markers. Numbers after a paragraph's text start at 1
/// again, as no other could follow it.
struct Remover<'a> {
    document: &'a Document,
    blocks: &'a Blocks,
    /// The outermost list.
    root: usize,
    quotes: usize,
    selected: RangeInclusive<usize>,
    edits: Vec<(Range<usize>, String)>,
    /// How many columns each line moves left.
    indents: BTreeMap<usize, usize>,
}

impl<'a> Remover<'a> {
    /// `replaceListWithText`
    fn new(document: &'a Document, blocks: &'a Blocks, item: usize, selected: RangeInclusive<usize>) -> Self {
        let mut outermost = item;
        while let Some(parent) = blocks.items[outermost].parent
            && !matches!(containers_around(blocks, outermost).last(), Some(Container::Quote))
        {
            outermost = parent;
        }
        let quotes = quotes_around(blocks, outermost);
        let root = blocks.items[outermost].list;
        Self { document, blocks, root, quotes, selected, edits: Vec::new(), indents: BTreeMap::new() }
    }

    /// `removeMarkers`
    fn edits(mut self) -> Vec<(Range<usize>, String)> {
        self.collect(self.root);
        for (line, indent) in std::mem::take(&mut self.indents) {
            self.edits.extend(Indent::of(self.document, line, self.quotes).moved(-(indent as isize)));
        }
        self.edits.sort_by_key(|(range, _)| range.start);
        // `replaceSafelyIn`: none that overlaps the one before it.
        let mut end = 0;
        self.edits.retain(|(range, _)| {
            let is_apart = range.start >= end;
            end = end.max(range.end);
            is_apart
        });
        self.edits
    }

    fn items(&self, list: usize) -> Vec<usize> {
        (0..self.blocks.items.len()).filter(|item| self.blocks.items[*item].list == list).collect()
    }

    /// The lists in an item.
    fn sublists(&self, item: usize) -> Vec<usize> {
        let children = self.blocks.items.iter().filter(|child| child.parent == Some(item));
        let mut lists: Vec<_> = children.map(|child| child.list).collect();
        lists.dedup();
        lists
    }

    /// `collectReplacements`
    fn collect(&mut self, list: usize) {
        let mut removed_before = None;
        let mut is_leading = true;
        let mut number = None;
        for item in self.items(list) {
            if self.is_selected(item) {
                self.remove_marker(item);
                removed_before = Some(item);
            } else {
                if is_leading && removed_before.is_some_and(|removed| self.ends_with_paragraph(removed)) {
                    number = self.blocks.items[item].number().filter(|number| *number != 1).map(|_| 1);
                }
                if let Some(number) = &mut number {
                    self.renumber(item, *number);
                    *number += 1;
                }
                is_leading = false;
            }
            for list in self.sublists(item) {
                self.collect(list);
            }
        }
    }

    fn lines(&self, item: usize) -> RangeInclusive<usize> {
        self.blocks.items[item].first..=self.blocks.items[item].last
    }

    /// Whether a line of it that isn't in a list in it is selected.
    fn is_selected(&self, item: usize) -> bool {
        let inner: Vec<_> = self.sublists(item).into_iter().flat_map(|list| self.items(list)).map(|item| self.lines(item)).collect();
        self.lines(item).any(|line| self.selected.contains(&line) && !inner.iter().any(|lines| lines.contains(&line)))
    }

    fn ends_with_paragraph(&self, item: usize) -> bool {
        let last = self.sublists(item).last().and_then(|list| self.items(*list).last().copied());
        last.is_none_or(|last| self.is_selected(last) && self.ends_with_paragraph(last))
    }

    /// `addMarkerRemoval`
    fn remove_marker(&mut self, item: usize) {
        let of = &self.blocks.items[item];
        let line: Vec<char> = self.document.line(of.first).chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        let blanks = |at: usize| line[at.min(line.len())..].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        let marker = of.sign..of.sign + of.marker.chars().count();
        let spaces = blanks(marker.end);
        // Only one blank belongs to a marker before code, or before nothing.
        let own = if marker.end + spaces == line.len() || spaces > 4 { 1 } else { spaces };
        let end = match &of.check_box {
            Some(task) => {
                let end = task.end - line[task.clone()].iter().rev().take_while(|c| matches!(c, ' ' | '\t')).count();
                end + blanks(end)
            }
            None => (marker.end + own).min(line.len()),
        };
        let offset = self.document.rope.line_to_char(of.first);
        self.edits.push((offset + marker.start..offset + end, String::new()));
        let indent = marker.len() + own;
        for line in of.first + 1..=of.last {
            *self.indents.entry(line).or_default() += indent;
        }
    }

    /// `addRenumbering`
    fn renumber(&mut self, item: usize, number: usize) {
        let of = &self.blocks.items[item];
        if of.number().is_none() {
            return;
        }
        let length = of.marker.chars().count();
        let sign = of.marker.chars().last().unwrap_or('.');
        let start = self.document.rope.line_to_char(of.first) + of.sign;
        self.edits.push((start..start + length, format!("{:<length$}", format!("{number}{sign}"))));
    }
}

/// Read the list at each active caret once for the three toolbar buttons.
pub(super) fn states(rope: &jolt_markdown::Rope, carets: &[usize]) -> [State; 3] {
    let mut states = [State { enabled: true, on: true }; 3];
    for &caret in carets {
        let line = rope.char_to_line(caret);
        let blocks = Blocks::with_lists(rope, line..line + 1);
        let first = blocks.item(line).and_then(|item| blocks.list(blocks.items[item].list).next());
        for (state, kind) in states.iter_mut().zip(jolt_markdown::KINDS) {
            state.on &= first.is_some_and(|item| kind.is_kind_of(item));
        }
        if !states.iter().any(|state| state.on) {
            break;
        }
    }
    states
}
