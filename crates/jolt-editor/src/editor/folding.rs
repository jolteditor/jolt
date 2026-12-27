// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FoldingModelImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FoldingAnchorsOverlayStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (the folding outline)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (presses on an arrow and a placeholder)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FoldingPopupManager.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java (doSetSelection)
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (calcSurroundingRange)
// - platform/platform-impl/src/com/intellij/codeInsight/hint/DocumentFragmentTooltipRenderer.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/EditorFragmentHint.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/EditorFragmentComponent.java
// - platform/platform-impl/src/com/intellij/util/animation/ShowHideAnimator.kt
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/UpdateFoldRegionsOperation.java
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/DocumentFoldingInfo.java
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/CollapseSelectionHandler.java
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/CollapseExpandDocCommentsHandler.java
// - platform/platform-impl/src/com/intellij/codeInsight/folding/impl/FoldingUtil.java
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/actions/BaseFoldingHandler.java, and the actions beside it
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/CollapseBlockHandlerImpl.java

//! The parts of the text that can be folded: which there are, folding them, and their arrows in the gutter.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::Task;

use super::*;
use crate::CodeFoldingSettings;

const PLACEHOLDER: &str = "...";
/// `FoldingModelSupport.PLACEHOLDER`.
const UNCHANGED_PLACEHOLDER: &str = "     ";
/// `AllIcons.Gutter.Fold`, 9 by 9.
const ARROW_SIZE: f32 = 9.;
/// `FoldingPopupManager.TOOLTIP_DELAY_MS`.
const POPUP_DELAY: Duration = Duration::from_millis(300);
/// `EditorFragmentHint.LINE_BORDER_THICKNESS` and `EMPTY_BORDER_THICKNESS`.
const LINE_BORDER: f32 = 1.;
const EMPTY_BORDER: f32 = 2.;
/// How many edits another view of the text can be behind.
const KNOWN_EDITS: usize = 100;
/// `ide.animation.showing.duration`, `ide.animation.hiding.delay` and `ide.animation.hiding.duration`.
const SHOWING: Duration = Duration::from_millis(130);
const HIDING_DELAY: Duration = Duration::from_millis(140);
const HIDING: Duration = Duration::from_millis(150);

/// The actions that fold and unfold.
pub const ACTIONS: &[&str] = &[
    "CollapseSelection",
    "CollapseBlock",
    "ExpandRegion",
    "CollapseRegion",
    "ExpandRegionRecursively",
    "CollapseRegionRecursively",
    "ExpandAllRegions",
    "CollapseAllRegions",
    "ExpandCollapseToggleAction",
    "ExpandToLevel1",
    "ExpandToLevel2",
    "ExpandToLevel3",
    "ExpandToLevel4",
    "ExpandToLevel5",
    "ExpandAllToLevel1",
    "ExpandAllToLevel2",
    "ExpandAllToLevel3",
    "ExpandAllToLevel4",
    "ExpandAllToLevel5",
    "ExpandDocComments",
    "CollapseDocComments",
];

pub use jolt_syntax::FoldKind as FoldingKind;

/// A part of the text that can be folded.
#[derive(Clone, Debug, PartialEq)]
pub struct FoldingRange {
    pub range: Range<usize>,
    pub kind: Option<FoldingKind>,
    /// What shows in its place.
    pub placeholder: Option<SharedString>,
}

/// Finds what can be folded in an editor's text.
pub trait FoldingProvider {
    /// Finds it in the text as it is now; the answer has none if that can't be said yet.
    fn ranges(&self, cx: &mut App) -> Option<Task<Option<Vec<FoldingRange>>>>;
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Region {
    pub range: Range<usize>,
    pub collapsed: bool,
    pub placeholder: SharedString,
    /// Whether it is collapsed at first; none for one made by hand.
    by_default: Option<bool>,
    /// Which of a comparison's parts without changes it is.
    pub unchanged: Option<usize>,
}

impl Region {
    fn covers(&self, other: &Self) -> bool {
        self.range.start <= other.range.start && other.range.end <= self.range.end
    }
}

/// A region as it was when the file was last open (`FoldingInfo`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct KeptFold {
    start: usize,
    end: usize,
    /// The line it starts on, to know it again.
    line: String,
    collapsed: bool,
    /// The placeholder of one made by hand, and the line it ends on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by_hand: Option<(String, String)>,
}

/// The line with the character `at`, as much of it as tells it from others.
fn line_at(at: usize, text: &ropey::Rope) -> String {
    const ENOUGH: usize = 100;
    let line = text.line(text.char_to_line(at.min(text.len_chars())));
    line.chars().skip_while(|c| c.is_whitespace()).take(ENOUGH).collect::<String>().trim_end().to_owned()
}

/// Whether each has something the other has not, and they have something in common.
fn crosses(one: &Range<usize>, other: &Range<usize>) -> bool {
    one.start < other.start && other.start < one.end && one.end < other.end
        || other.start < one.start && one.start < other.end && other.end < one.end
}

/// The first and the last line of some characters.
fn lines(range: &Range<usize>, text: &ropey::Rope) -> (usize, usize) {
    let line = |at: usize| text.char_to_line(at.min(text.len_chars()));
    (line(range.start), line(range.end.saturating_sub(1).max(range.start)))
}

pub(super) fn found_in_tree(syntax: &jolt_syntax::Syntax, text: &ropey::Rope) -> Vec<FoldingRange> {
    syntax.parse(text, None);
    let found = syntax.folds(text).into_iter();
    let shown = |fold: jolt_syntax::Fold| FoldingRange {
        range: text.byte_to_char(fold.range.start)..text.byte_to_char(fold.range.end),
        kind: fold.kind,
        placeholder: Some(fold.placeholder.into()),
    };
    found.map(shown).collect()
}

/// What servers found, with what only the syntax tree tells: which are methods and documentation, the comment at the
/// start of the file, and the regions that comments name.
fn completed(mut found: Vec<FoldingRange>, parsed: Vec<FoldingRange>, text: &ropey::Rope) -> Vec<FoldingRange> {
    let mut on_lines: HashMap<_, usize> = HashMap::new();
    for (i, range) in found.iter().enumerate().rev() {
        on_lines.insert(lines(&range.range, text), i);
    }
    for fold in parsed {
        let on = lines(&fold.range, text);
        match on_lines.get(&on) {
            Some(&i) if on.0 < on.1 => {
                if matches!(found[i].kind, None | Some(FoldingKind::Comment)) {
                    found[i].kind = fold.kind;
                }
            }
            _ if matches!(fold.kind, Some(FoldingKind::FileHeader | FoldingKind::Region { .. })) => found.push(fold),
            _ => {}
        }
    }
    found
}

/// The regions by their start, then their end (`FoldRegionsTree`). One is within another, or they are apart.
#[derive(Clone, Debug, Default)]
pub(super) struct Folds(pub(super) Vec<Region>);

impl Folds {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn any_collapsed(&self) -> bool {
        self.0.iter().any(|region| region.collapsed)
    }

    /// The collapsed regions in no other collapsed one (`fetchTopLevel`).
    pub fn outermost(&self) -> impl Iterator<Item = &Region> {
        let mut collapsed: Vec<_> = self.0.iter().filter(|region| region.collapsed).collect();
        collapsed.sort_by_key(|region| (region.range.start, std::cmp::Reverse(region.range.end)));
        let mut end = 0;
        collapsed.into_iter().filter(move |region| {
            let shown = region.range.start >= end;
            end = end.max(region.range.end);
            shown
        })
    }

    /// The outermost collapsed region that hides the caret at `offset`, which is not at its ends.
    fn hiding(&self, offset: usize) -> Option<&Region> {
        let hides = self.0.iter().filter(|region| region.collapsed && region.range.start < offset && offset < region.range.end);
        hides.min_by_key(|region| (region.range.start, std::cmp::Reverse(region.range.end)))
    }

    /// The outermost collapsed region with the character at `offset` (`getCollapsedRegionAtOffset`).
    pub fn collapsed_at(&self, offset: usize) -> Option<Range<usize>> {
        let hides = self.0.iter().filter(|region| region.collapsed && region.range.contains(&offset));
        hides.min_by_key(|region| (region.range.start, std::cmp::Reverse(region.range.end))).map(|region| region.range.clone())
    }

    /// `EditorUtil.calcSurroundingRange`: some lines with those that folded text joins to them.
    pub fn joined_lines(&self, doc: &Document, (mut first, mut last): (usize, usize)) -> (usize, usize) {
        let line = |at: usize| doc.position_of(at).0;
        while let Some(before) = self.collapsed_at(doc.char_index(first, 0)).map(|fold| line(fold.start)).filter(|line| *line < first) {
            first = before;
        }
        while let Some(after) =
            self.collapsed_at(doc.char_index(last, doc.line_len(last))).map(|fold| line(fold.end)).filter(|line| *line > last)
        {
            last = after;
        }
        (first, last)
    }

    /// `CaretImpl.doSetSelection`: what is selected with all of the folded text that its ends are in.
    pub fn whole(&self, selected: Range<usize>) -> Range<usize> {
        let first = self.collapsed_at(selected.start).map_or(selected.start, |fold| fold.start);
        let last = self.collapsed_at(selected.end).filter(|fold| fold.start < selected.end);
        first..last.map_or(selected.end, |fold| fold.end)
    }

    /// Expands what hides `offset`. Whether there was something.
    pub fn reveal(&mut self, offset: usize) -> bool {
        let hides = |region: &&mut Region| region.collapsed && region.range.start < offset && offset < region.range.end;
        self.0.iter_mut().filter(hides).map(|region| region.collapsed = false).count() > 0
    }

    /// Where the caret goes from an end of a collapsed region over it.
    pub fn across(&self, offset: usize, right: bool) -> Option<usize> {
        let mut outermost = self.outermost();
        if right {
            outermost.find(|region| region.range.start == offset).map(|region| region.range.end)
        } else {
            outermost.find(|region| region.range.end == offset).map(|region| region.range.start)
        }
    }

    /// Follows the replacement of `start..end` by `length` characters. A region that loses an end is gone.
    pub fn edit(&mut self, start: usize, end: usize, length: usize) {
        self.0.retain_mut(|region| {
            let r = &mut region.range;
            if r.start >= end {
                r.start = r.start - end + start + length;
                r.end = r.end - end + start + length;
            } else if r.end > start {
                if r.start > start || r.end < end || r.start == start && r.end == end {
                    return false;
                }
                r.end = r.end - end + start + length;
            }
            r.start < r.end
        });
    }

    /// `findFoldRegionStartingAtLine`: the only one that starts in the characters `line`.
    fn starting_in(&self, line: Range<usize>) -> Option<usize> {
        let first = self.0.partition_point(|region| region.range.start < line.start);
        let starts = |at: usize| self.0.get(at).is_some_and(|region| region.range.start <= line.end);
        (starts(first) && !starts(first + 1)).then_some(first)
    }

    /// `getFoldRegionsAtOffset`: those around `offset` or ending there, the last to start first, and of those that start
    /// together the last to end (`BY_START_OFFSET_THEN_END_OFFSET`).
    fn at(&self, offset: usize) -> Vec<usize> {
        let around = |at: &usize| self.0[*at].range.start <= offset && offset <= self.0[*at].range.end;
        let mut found: Vec<_> = (0..self.0.len()).filter(around).collect();
        found.sort_by_key(|at| std::cmp::Reverse((self.0[*at].range.start, self.0[*at].range.end)));
        found
    }

    fn within(&self, range: &Range<usize>) -> Vec<usize> {
        (0..self.0.len()).filter(|at| range.start <= self.0[*at].range.start && self.0[*at].range.end <= range.end).collect()
    }

    fn set(&mut self, regions: &[usize], collapsed: bool) {
        regions.iter().for_each(|at| self.0[*at].collapsed = collapsed);
    }

    /// `getFoldRegionsForCaret`: the region at the caret and those in it.
    fn for_caret(&self, offset: usize, line: Range<usize>, collapse: bool) -> Vec<usize> {
        let root = self.starting_in(line).filter(|root| !collapse || !self.0[*root].collapsed);
        let root = root.or_else(|| self.at(offset).into_iter().find(|at| self.0[*at].collapsed != collapse));
        root.map(|root| self.within(&self.0[root].range)).unwrap_or_default()
    }

    /// `BaseExpandToLevelAction`: expands `levels` of regions, in all of the text or in the region `root`, and collapses those
    /// in them.
    fn expand_to_level(&mut self, levels: usize, root: Option<usize>) {
        // The order of the tree: each before those in it (`createFoldTreeIterator`).
        let mut order: Vec<_> = (0..self.0.len()).collect();
        order.sort_by_key(|at| (self.0[*at].range.start, std::cmp::Reverse(self.0[*at].range.end)));
        let mut root_level = if root.is_none() { Some(1) } else { None };
        let mut around: Vec<usize> = Vec::new();
        for at in order {
            while let Some(&last) = around.last()
                && !self.0[last].covers(&self.0[at])
            {
                around.pop();
                if Some(last) == root {
                    root_level = None;
                }
            }
            around.push(at);
            if Some(at) == root {
                root_level = Some(around.len());
            }
            if let Some(level) = root_level.map(|root| around.len() - root)
                && level <= levels
            {
                self.0[at].collapsed = level == levels;
            }
        }
    }

    /// `CollapseAllRegionsAction` and `ExpandAllRegionsAction`, in the characters `selection` if some are there. Expanding first
    /// leaves out those that are collapsed by default.
    fn set_all(&mut self, collapsed: bool, selection: Option<Range<usize>>) {
        let selected = selection.map(|selection| self.within(&selection)).filter(|selected| !selected.is_empty());
        let regions = selected.unwrap_or_else(|| (0..self.0.len()).collect());
        let first = |at: &usize| self.0[*at].collapsed && self.0[*at].by_default == Some(false);
        let step: Vec<_> = regions.iter().copied().filter(first).collect();
        self.set(if collapsed || step.is_empty() { &regions } else { &step }, collapsed);
    }

    /// Adds a region made by hand, unless it crosses another.
    fn add(&mut self, range: Range<usize>) -> bool {
        if self.0.iter().any(|region| crosses(&range, &region.range)) {
            return false;
        }
        self.0.push(Region { range, collapsed: true, placeholder: PLACEHOLDER.into(), by_default: None, unchanged: None });
        self.0.sort_by_key(|region| (region.range.start, region.range.end));
        true
    }

    /// Takes these parts without changes for those there were (`FoldingModelSupport.addFolding`): each one that no other
    /// region crosses, or has the range of.
    pub fn set_unchanged(&mut self, folds: Vec<super::unchanged_folds::UnchangedFold>) {
        self.0.retain(|region| region.unchanged.is_none());
        let others: Vec<_> = self.0.iter().map(|region| region.range.clone()).collect();
        let mut taken = std::collections::HashSet::new();
        for fold in folds {
            let range = fold.range;
            let is_free = others.iter().all(|other| *other != range && !crosses(other, &range));
            if range.is_empty() || !is_free || !taken.insert((range.start, range.end)) {
                continue;
            }
            let (placeholder, unchanged) = (UNCHANGED_PLACEHOLDER.into(), Some(fold.id));
            self.0.push(Region { range, collapsed: fold.collapsed, placeholder, by_default: None, unchanged });
        }
        self.0.sort_by_key(|region| (region.range.start, region.range.end));
    }

    /// Adds a collapsed region.
    pub fn add_collapsed(&mut self, range: Range<usize>, placeholder: SharedString) {
        if self.add(range.clone()) {
            self.0.iter_mut().filter(|region| region.range == range).for_each(|region| region.placeholder = placeholder.clone());
        }
    }

    /// Collapses the first of some blocks that isn't yet; one made by hand for a block in it goes. Gives what is collapsed then.
    fn collapse_block(&mut self, blocks: impl Iterator<Item = Range<usize>>) -> Option<Range<usize>> {
        let (mut last, mut by_hand) = (None, None);
        for block in blocks {
            if let Some(known) = self.0.iter_mut().find(|region| region.range == block) {
                if !known.collapsed {
                    known.collapsed = true;
                    return Some(block);
                }
                if known.by_default.is_none() {
                    by_hand = Some(block.clone());
                }
                last = Some(block);
                continue;
            }
            if !self.add(block.clone()) {
                break;
            }
            for region in &mut self.0 {
                if region.range == block {
                    region.placeholder = "{...}".into();
                }
            }
            self.0.retain(|region| by_hand.as_ref() != Some(&region.range));
            return Some(block);
        }
        // With none left the last one made by hand unfolds.
        self.0.retain(|region| by_hand.as_ref() != Some(&region.range));
        last
    }

    /// Takes the regions `found`, with whether each is collapsed by default, for those found before. The same regions, and those
    /// that only one end moved of, stay as they are; `first` ones are as by default, but those that touch `first` (the
    /// caret's line) and the ones around `caret` are expanded.
    fn update(&mut self, found: Vec<(FoldingRange, bool)>, first: Option<Range<usize>>, caret: usize) {
        let (mut regions, known): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.0).into_iter().partition(|region| region.by_default.is_none());
        let same: HashMap<_, _> = known.iter().map(|region| ((region.range.start, region.range.end), region)).collect();
        let kept: std::collections::HashSet<_> = found.iter().map(|(found, _)| (found.range.start, found.range.end)).collect();
        let moved = || known.iter().filter(|region| region.collapsed && !kept.contains(&(region.range.start, region.range.end)));
        let starts: std::collections::HashSet<_> = moved().map(|region| region.range.start).collect();
        let ends: std::collections::HashSet<_> = moved().map(|region| region.range.end).collect();
        for (FoldingRange { range, placeholder, .. }, default) in found {
            // One line, as in the text.
            let placeholder =
                placeholder.map(|text| if text.contains(['\n', '\r']) { text.replace(['\n', '\r'], " ").into() } else { text });
            let collapsed = match (same.get(&(range.start, range.end)), &first) {
                (Some(region), _) if region.by_default == Some(default) => region.collapsed,
                // Its default changed.
                (Some(_), _) => default,
                (None, Some(line)) => default && (line.end < range.start || range.end < line.start),
                (None, None) => (starts.contains(&range.start) || ends.contains(&range.end)) && !(range.start < caret && caret < range.end),
            };
            let placeholder = placeholder.filter(|text| !text.is_empty()).unwrap_or(PLACEHOLDER.into());
            regions.push(Region { range, collapsed, placeholder, by_default: Some(default), unchanged: None });
        }
        // Those made by hand first, so that they stay.
        regions.sort_by_key(|region| (region.range.start, std::cmp::Reverse(region.range.end), region.by_default.is_some()));
        let mut around: Vec<Range<usize>> = Vec::new();
        for region in regions {
            while around.last().is_some_and(|last| last.end <= region.range.start) {
                around.pop();
            }
            if around.last().is_some_and(|last| last.end < region.range.end || *last == region.range) {
                continue;
            }
            around.push(region.range.clone());
            self.0.push(region);
        }
        self.0.sort_by_key(|region| (region.range.start, region.range.end));
    }

    /// Collapses and expands the regions as those `kept`, and drops those from it. With `caret`, a region around that is
    /// expanded (`expandRegionBlessForNewLife`).
    fn put_kept(&mut self, kept: &mut Vec<KeptFold>, text: &ropey::Rope, caret: Option<usize>) {
        if kept.is_empty() {
            return;
        }
        let mut on_line: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, region) in self.0.iter().enumerate() {
            on_line.entry(line_at(region.range.start, text)).or_default().push(at);
        }
        let mut by_hand = Vec::new();
        kept.retain(|kept| {
            let range = kept.start..kept.end;
            if let Some((placeholder, last)) = &kept.by_hand {
                let is_same = line_at(range.start, text) == kept.line && line_at(range.end, text) == *last;
                if range.start < range.end && range.end <= text.len_chars() && is_same {
                    by_hand.push((range, placeholder.clone(), kept.collapsed));
                }
                return false;
            }
            let alike = on_line.get(&kept.line).map_or(&[][..], Vec::as_slice);
            let exact = alike.iter().copied().find(|at| self.0[*at].range == range);
            // The text can have changed elsewhere, so also the only one that begins with the same line.
            let Some(at) = exact.or(if let [only] = alike { Some(*only) } else { None }) else { return true };
            let region = &mut self.0[at];
            region.collapsed = kept.collapsed && caret.is_none_or(|caret| caret <= region.range.start || region.range.end <= caret);
            false
        });
        for (range, placeholder, collapsed) in by_hand {
            self.add_collapsed(range.clone(), placeholder.into());
            self.0.iter_mut().filter(|region| region.range == range).for_each(|region| region.collapsed = collapsed);
        }
    }

    /// Gives the regions the ranges of those in `found` on the same lines: a server and the syntax tree can differ about
    /// where on a line one starts.
    fn follow(&mut self, found: &[(FoldingRange, bool)], text: &ropey::Rope) {
        let exact: std::collections::HashSet<_> = found.iter().map(|(found, _)| (found.range.start, found.range.end)).collect();
        let on_lines: HashMap<_, _> = found.iter().rev().map(|(found, _)| (lines(&found.range, text), &found.range)).collect();
        let mut taken: std::collections::HashSet<_> = self.0.iter().map(|region| (region.range.start, region.range.end)).collect();
        for region in self.0.iter_mut().filter(|region| region.by_default.is_some()) {
            if exact.contains(&(region.range.start, region.range.end)) {
                continue;
            }
            let on = lines(&region.range, text);
            if let Some(range) = on_lines.get(&on).filter(|range| on.0 < on.1 && taken.insert((range.start, range.end))) {
                region.range = (*range).clone();
            }
        }
        self.0.sort_by_key(|region| (region.range.start, region.range.end));
    }

    /// `FoldingAnchorsOverlayStrategy.getAnchorsToDisplay`: the arrows of the rows that show the characters `shown`, in which a
    /// character's row is `row`, and those for the regions' ends if `endings`.
    fn arrows(&self, shown: Range<usize>, endings: bool, line: impl Fn(usize) -> usize, row: impl Fn(usize) -> usize) -> Vec<Arrow> {
        let hidden: Vec<_> = self.outermost().map(|region| &region.range).collect();
        let is_visible = |region: &&Region| {
            let around = hidden[..hidden.partition_point(|hidden| hidden.start <= region.range.start)].last();
            around.is_none_or(|around| around.end < region.range.end || **around == region.range || around.end <= region.range.start)
        };
        let mut regions: Vec<_> =
            self.0.iter().filter(|region| region.range.end >= shown.start && region.range.start <= shown.end).filter(is_visible).collect();
        // The region with the greatest end first (`fetchVisible`).
        regions.sort_by_key(|region| std::cmp::Reverse(region.range.end));
        let mut arrows: HashMap<usize, Arrow> = HashMap::new();
        for region in regions {
            // A region in one line has no arrow.
            if line(region.range.start) == line(region.range.end) {
                continue;
            }
            // `skipFoldingAnchor`: a comparison's folded parts have none (`HIDE_GUTTER_RENDERER_FOR_COLLAPSED`).
            if region.collapsed && region.unchanged.is_some() {
                continue;
            }
            let (first, last) = (row(region.range.start), row(region.range.end));
            let height = if region.collapsed { 0 } else { last - first };
            let mut add = |row, kind| {
                if arrows.get(&row).is_none_or(|before| before.height >= height) {
                    arrows.insert(row, Arrow { row, kind, height, range: region.range.clone() });
                }
            };
            add(first, if region.collapsed { ArrowKind::Collapsed } else { ArrowKind::Top });
            if endings && !region.collapsed {
                add(last, ArrowKind::Bottom);
            }
        }
        let mut arrows: Vec<_> = arrows.into_values().collect();
        arrows.sort_by_key(|arrow| arrow.row);
        arrows
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ArrowKind {
    Collapsed,
    Top,
    Bottom,
}

/// `DisplayedFoldingAnchor`.
#[derive(Clone, Debug, PartialEq)]
struct Arrow {
    row: usize,
    kind: ArrowKind,
    /// The rows from the region's first to its last.
    height: usize,
    range: Range<usize>,
}

/// `ShowHideAnimator` of the arrows of expanded regions (`myAlphaContext`).
#[derive(Clone, Copy, Default)]
struct Fade {
    shown: bool,
    /// How much of them showed when that changed, and when it did.
    from: f32,
    since: Option<Instant>,
}

impl Fade {
    fn value(&self, now: Instant) -> f32 {
        let to = f32::from(u8::from(self.shown));
        let Some(since) = self.since else { return to };
        let (delay, duration) = match self.shown {
            true => (Duration::ZERO, SHOWING.mul_f32(1. - self.from)),
            false if self.from >= 1. => (HIDING_DELAY, HIDING),
            false => (Duration::ZERO, HIDING.mul_f32(self.from)),
        };
        let done = now.saturating_duration_since(since).saturating_sub(delay).as_secs_f32();
        if done >= duration.as_secs_f32() { to } else { self.from + (to - self.from) * done / duration.as_secs_f32() }
    }

    /// Whether that is news.
    fn set(&mut self, shown: bool, now: Instant) -> bool {
        if self.shown == shown {
            return false;
        }
        *self = Self { from: self.value(now), shown, since: Some(now) };
        true
    }
}

/// An edit another view of the text may not have yet: the text before, and what was replaced by how much.
type Known = (ropey::Rope, usize, usize, usize);

#[derive(Default)]
pub(super) struct Folding {
    provider: Option<Rc<dyn FoldingProvider>>,
    asking: asking::Asking,
    /// The settings when it was asked.
    asked_with: CodeFoldingSettings,
    /// Whether what was found was taken once, collapsed as by default.
    applied: bool,
    /// Regions of when the file was last open that weren't found yet.
    kept: Vec<KeptFold>,
    /// Where the caret was that a collapsed region hides, and where it is now (`SAVED_CARET_POSITION`).
    saved_caret: Option<(Position, Position)>,
    edits: VecDeque<Known>,
    /// The placeholder pressed (`myMouseSelectedRegion`).
    pressed: Option<Range<usize>>,
    arrows: Fade,
    popup: Option<FoldedText>,
    /// The rows that the error stripe's marks were placed by.
    marked_in: std::rc::Weak<projection::Projection>,
    /// The folded part without changes that the mouse is over, here or on the comparison's other side, and here.
    pub hovered_unchanged: Option<usize>,
    pub over_unchanged: Option<usize>,
    /// Where a button went down.
    pub pressed_at: Option<Point<Pixels>>,
}

/// The text of what is folded under the mouse, shown after a while.
struct FoldedText {
    range: Range<usize>,
    /// Where the view was: scrolling closes it.
    scroll: Point<Pixels>,
    shown: bool,
    _delay: Task<()>,
    _keys: gpui::Subscription,
}

impl Editor {
    pub fn set_folding_provider(&mut self, provider: Option<Rc<dyn FoldingProvider>>) {
        self.folding.provider = provider;
        self.folding.asking.stop();
    }

    /// Asks again though the text is the same.
    pub fn refresh_folding(&mut self, cx: &mut Context<Self>) {
        self.folding.asking.restart();
        cx.notify();
    }

    /// For the debug port: each region's range, its placeholder if it is collapsed, and whether that is so by default.
    /// First takes the regions of `START END PLACEHOLDER;…` as found.
    pub fn debug_folding(&mut self, found: &str, cx: &mut Context<Self>) -> String {
        if !found.is_empty() {
            let parse = |region: &str| {
                let mut fields = region.splitn(3, ' ');
                let range = fields.next()?.parse().ok()?..fields.next()?.parse().ok()?;
                Some(FoldingRange { range, kind: None, placeholder: fields.next().map(|text| text.to_owned().into()) })
            };
            self.take_found(found.split(';').filter_map(parse).collect(), cx);
        }
        let regions = self.layout.folds.0.iter().map(|region| {
            let (Range { start, end }, by_default) = (&region.range, region.by_default);
            let hand = if by_default.is_none() { " by hand" } else { "" };
            let default = if by_default == Some(true) { " by default" } else { "" };
            if region.collapsed {
                format!("{start}-{end} {:?}{hand}{default}", region.placeholder)
            } else {
                format!("{start}-{end}{hand}{default}")
            }
        });
        regions.collect::<Vec<_>>().join(", ")
    }

    /// Asks about the text shown, if it isn't the one asked about before.
    pub(super) fn watch_folding(&mut self, cx: &mut Context<Self>) {
        if self.kind != EditorKind::MainEditor || self.folding.provider.is_none() && self.document.syntax().is_none() {
            return;
        }
        // `applyCodeFoldingSettingsChanges`.
        let settings = CodeFoldingSettings::get(cx);
        if self.folding.asked_with != settings {
            self.folding.asking.restart();
            self.folding.asked_with = settings;
        }
        let shown = self.document.rope().clone();
        let Some((text, delay)) = self.folding.asking.next(&shown) else { return };
        let (provider, syntax) = (self.folding.provider.clone(), self.document.syntax().cloned());
        self.folding.asking.request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let rope = text.clone();
            let parsed = cx.background_spawn(async move { syntax.map(|syntax| found_in_tree(&syntax, &rope)).unwrap_or_default() }).await;
            let asked = this.update(cx, |this, cx| {
                let asked = provider.and_then(|provider| provider.ranges(cx));
                // At first also until the servers answer, which can take a while.
                if text.is_instance(this.document.rope()) && (asked.is_none() || !this.folding.applied) {
                    this.take_found(parsed.clone(), cx);
                }
                asked
            });
            let Ok(Some(asked)) = asked else { return };
            let found = asked.await;
            this.update(cx, |this, cx| {
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                match (this.folding.asking.asks_again(found.is_some()), found) {
                    (_, Some(found)) => this.take_found(completed(found, parsed, &text), cx),
                    (true, None) => cx.notify(),
                    (false, None) => this.take_found(parsed, cx),
                }
            })
            .ok();
        }));
    }

    /// Places the error stripe's marks again once other rows show.
    pub(super) fn follow_rows(&mut self, cx: &mut Context<Self>) {
        let rows = self.projection(cx).map(|view| Rc::downgrade(&view)).unwrap_or_default();
        if !rows.ptr_eq(&self.folding.marked_in) {
            self.folding.marked_in = rows;
            self.update_stripe_marks(cx);
        }
    }

    /// The characters of a line, without its break.
    fn line_chars(&self, line: usize) -> Range<usize> {
        let start = self.document.char_index(line, 0);
        start..start + self.document.line_len(line)
    }

    fn is_doc_comment(&self, range: &Range<usize>) -> bool {
        let spans = self.document.highlights(range.start..range.start + 1);
        // YAML shows all its comments as those.
        spans.iter().any(|span| span.keys.contains(&"DEFAULT_DOC_COMMENT") && span.keys[0] != "YAML_COMMENT")
    }

    pub(super) fn take_found(&mut self, found: Vec<FoldingRange>, cx: &mut Context<Self>) {
        let settings = CodeFoldingSettings::get(cx);
        let by_default = |found: &FoldingRange| match found.kind {
            Some(FoldingKind::Imports) => settings.imports,
            Some(FoldingKind::FileHeader) => settings.file_header,
            Some(FoldingKind::DocComment) => settings.doc_comments,
            Some(FoldingKind::Method) => settings.methods,
            Some(FoldingKind::Region { collapsed }) => settings.custom_regions || collapsed,
            Some(FoldingKind::FrontMatter) => settings.front_matter,
            Some(FoldingKind::Link) => settings.links,
            Some(FoldingKind::Table) => settings.tables,
            Some(FoldingKind::CodeFence) => settings.code_fences,
            Some(FoldingKind::Tag) => settings.xml_tags,
            Some(FoldingKind::StyleAttribute) => settings.style_attributes,
            Some(FoldingKind::Entity) => settings.entities,
            Some(FoldingKind::DataUri) => settings.data_uris,
            Some(FoldingKind::Comment) | None => false,
        };
        let found: Vec<_> = found.into_iter().map(|found| (by_default(&found), found)).map(|(default, found)| (found, default)).collect();
        let is_first = !self.folding.applied;
        let first = (!std::mem::replace(&mut self.folding.applied, true)).then(|| self.line_chars(self.caret.line));
        let caret = self.caret_offset();
        let mut folds = self.layout.folds.clone();
        folds.follow(&found, self.document.rope());
        folds.update(found, first, caret);
        folds.put_kept(&mut self.folding.kept, self.document.rope(), is_first.then_some(caret));
        if folds.0 != self.layout.folds.0 {
            self.change_folds(true, |now| *now = folds, cx);
        }
    }

    /// `DocumentFoldingInfo.loadFromEditor`: the regions that aren't as by default, and those made by hand.
    pub(super) fn folds_to_keep(&self) -> Vec<KeptFold> {
        if !self.folding.applied {
            return self.folding.kept.clone();
        }
        let (caret, text) = (self.caret_offset(), self.document.rope());
        let is_kept = |region: &&Region| {
            let around = region.range.start <= caret && caret <= region.range.end;
            region.by_default.is_none_or(|default| (default && !around) != region.collapsed)
        };
        let keep = |region: &Region| KeptFold {
            start: region.range.start,
            end: region.range.end,
            line: line_at(region.range.start, text),
            collapsed: region.collapsed,
            by_hand: region.by_default.is_none().then(|| (region.placeholder.to_string(), line_at(region.range.end, text))),
        };
        self.layout.folds.0.iter().filter(is_kept).map(keep).collect()
    }

    /// `DocumentFoldingInfo.setToEditor`: puts the regions back that [`Editor::folds_to_keep`] told, now or once they are found.
    pub(super) fn keep_folds(&mut self, kept: Vec<KeptFold>, cx: &mut Context<Self>) {
        self.folding.kept = kept;
        if self.folding.applied && !self.folding.kept.is_empty() {
            let mut folds = self.layout.folds.clone();
            folds.put_kept(&mut self.folding.kept, self.document.rope(), None);
            if folds.0 != self.layout.folds.0 {
                self.change_folds(true, |now| *now = folds, cx);
            }
        }
    }

    /// `runBatchFoldingOperation`: carets that get hidden go to the region's start, and back when it is expanded. With `keep`,
    /// the caret's row stays where it is in the view, or the first one if the caret is out of it.
    pub(super) fn change_folds(&mut self, keep: bool, change: impl FnOnce(&mut Folds), cx: &mut Context<Self>) {
        let kept = self.save_position(cx);

        change(&mut self.layout.folds);
        self.layout.forget();

        let saved = self.folding.saved_caret.filter(|(_, shown)| *shown == self.caret).map(|(saved, _)| saved);
        let origin = saved.unwrap_or(self.caret);
        let hides = |this: &Self, place: Position| this.layout.folds.hiding(this.char_index(place)).map(|region| region.range.start);
        let hidden_at = hides(self, origin).map(|start| self.position_of(start));
        let caret = hidden_at.unwrap_or(origin);
        let own = self.own_caret();
        if caret != self.caret {
            self.beside_wrap = None;
            self.desired_x = None;
            self.set_past_hints(0);
            self.set_in_tab(0);
        }
        // `onFoldProcessingEnd`: a selection with an end that isn't shown goes.
        let shown = |this: &Self, own: CaretState, caret: Position| {
            let (start, end) = own.selection();
            if hides(this, start).or(hides(this, end)).is_some() { CaretState::at(caret) } else { own.with_caret(caret) }
        };
        self.put_own_caret(shown(self, own, caret));
        self.folding.saved_caret = hidden_at.map(|shown| (origin, shown));
        let others = self.other_carets().into_iter();
        let others: Vec<_> =
            others.map(|own| shown(self, own, hides(self, own.caret).map_or(own.caret, |start| self.position_of(start)))).collect();
        self.put_other_carets(others);
        self.merge_carets();

        if keep {
            self.restore_position(kept, cx);
        }
        self.clamp_scroll(cx);
        cx.notify();
    }

    /// The caret moved: it doesn't go back to where a region hid it (`flushCaretPosition`).
    pub(super) fn forget_folded_caret(&mut self) {
        self.folding.saved_caret = None;
    }

    pub fn can_fold_selection(&self) -> bool {
        self.has_selection() || !self.layout.folds.at(self.caret_offset()).is_empty()
    }

    /// Runs a folding action. Whether `id` is one.
    pub(super) fn fold_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !ACTIONS.contains(&id) {
            return false;
        }
        if id == "CollapseSelection" {
            self.collapse_selection(window, cx);
            return true;
        }
        if id == "CollapseBlock" {
            self.collapse_block(cx);
            return true;
        }
        let offset = self.caret_offset();
        let line = self.line_chars(self.caret.line);
        let carets: Vec<_> =
            self.carets().into_iter().map(|caret| (self.char_index(caret.caret), self.line_chars(caret.caret.line))).collect();
        let selection = self.selection().map(|(start, end)| self.char_index(start)..self.char_index(end));
        let docs: Vec<_> = match id {
            "ExpandDocComments" | "CollapseDocComments" => {
                (0..self.layout.folds.0.len()).filter(|at| self.is_doc_comment(&self.layout.folds.0[*at].range)).collect()
            }
            _ => Vec::new(),
        };
        let level = id.chars().last().and_then(|level| level.to_digit(10)).map(|level| level as usize);
        let change = |folds: &mut Folds| match id {
            "CollapseRegion" => {
                for (_, line) in carets {
                    let at_line = folds.starting_in(line).filter(|at| !folds.0[*at].collapsed);
                    let found = at_line.or_else(|| folds.at(offset).into_iter().find(|at| !folds.0[*at].collapsed));
                    folds.set(found.as_slice(), true);
                }
            }
            "ExpandRegion" => {
                for (offset, line) in carets {
                    let at_line = folds.starting_in(line).filter(|at| folds.0[*at].collapsed);
                    let found = at_line.or_else(|| folds.at(offset).into_iter().rev().find(|at| folds.0[*at].collapsed));
                    folds.set(found.as_slice(), false);
                }
            }
            "ExpandCollapseToggleAction" => {
                if let Some(at) = folds.starting_in(line).or_else(|| folds.at(offset).first().copied()) {
                    folds.0[at].collapsed = !folds.0[at].collapsed;
                }
            }
            "CollapseRegionRecursively" => folds.set(&folds.for_caret(offset, line, true), true),
            "ExpandRegionRecursively" => folds.set(&folds.for_caret(offset, line, false), false),
            "CollapseAllRegions" => folds.set_all(true, selection),
            "ExpandAllRegions" => folds.set_all(false, selection),
            "CollapseDocComments" => folds.set(&docs, true),
            "ExpandDocComments" => folds.set(&docs, false),
            _ => {
                let Some(level) = level else { return };
                if id.starts_with("ExpandAll") {
                    folds.expand_to_level(level, None);
                } else if let Some(root) = folds.starting_in(line).or_else(|| folds.at(offset).first().copied()) {
                    folds.expand_to_level(level, Some(root));
                }
            }
        };
        self.change_folds(true, change, cx);
        true
    }

    /// Whether its language has blocks of code to fold.
    pub fn can_fold_blocks(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| {
            !matches!(
                syntax.language().name,
                "python" | "yaml" | "json" | "toml" | "html" | "xml" | "markdown" | "markdown_inline" | "ruby"
            )
        })
    }

    /// `CollapseBlockHandlerImpl`: the innermost block of code around the caret that isn't folded.
    fn collapse_block(&mut self, cx: &mut Context<Self>) {
        self.document.parse(Some(super::highlighting::PARSE_BUDGET));
        let Some(syntax) = self.document.syntax() else { return };
        let rope = self.document.rope();
        let blocks = syntax.code_blocks(rope, rope.char_to_byte(self.caret_offset()));
        let blocks = blocks.into_iter().map(|block| rope.byte_to_char(block.start)..rope.byte_to_char(block.end));
        let mut folds = self.layout.folds.clone();
        let Some(range) = folds.collapse_block(blocks) else { return };
        self.anchor = None;
        self.caret = self.position_of(range.end);
        self.change_folds(true, |now| *now = folds, cx);
    }

    /// `CollapseSelectionHandler`.
    fn collapse_selection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (start, mut end) = self.selected_chars();
        if start == end {
            let Some(at) = self.layout.folds.at(start).first().copied() else { return };
            let change = |folds: &mut Folds| {
                if folds.0[at].by_default.is_none() {
                    folds.0.remove(at);
                } else {
                    folds.0[at].collapsed = !folds.0[at].collapsed;
                }
            };
            return self.change_folds(true, change, cx);
        }
        if self.document.text(end - 1, end) == "\n" {
            end -= 1;
            if start < end && self.document.text(end - 1, end) == "\r" {
                end -= 1;
            }
        }
        if let Some(at) = self.layout.folds.0.iter().position(|region| region.range == (start..end)) {
            if self.layout.folds.0[at].by_default.is_some() {
                self.information_hint("Cannot remove auto-generated fold region", cx);
            } else {
                self.change_folds(true, |folds| drop(folds.0.remove(at)), cx);
            }
            return;
        }
        if start == end {
            return;
        }
        let mut folds = self.layout.folds.clone();
        if !folds.add(start..end) {
            let options = jolt_ui::alert_dialog::AlertOptions {
                title: "Fold Selection".into(),
                message: "Overlapping fold region(s) exist".into(),
                options: vec!["Remove".into(), "Cancel".into()],
                default: 1,
                icon: jolt_ui::alert_dialog::AlertIcon::Warning,
                do_not_ask: None,
                help: false,
            };
            let (this, text) = (cx.weak_entity(), self.document.rope().clone());
            let on_close = move |choice, cx: &mut App| {
                if choice != Some(0) {
                    return;
                }
                let fold = |this: &mut Self, cx: &mut Context<Self>| {
                    if text.is_instance(this.document.rope()) {
                        let mut folds = this.layout.folds.clone();
                        folds.0.retain(|region| !crosses(&(start..end), &region.range));
                        folds.add(start..end);
                        this.fold_selection(start, folds, cx);
                    }
                };
                this.update(cx, fold).ok();
            };
            jolt_ui::alert_dialog::AlertDialog::show(options, window, on_close, cx);
            return;
        }
        self.fold_selection(start, folds, cx);
    }

    fn fold_selection(&mut self, start: usize, folds: Folds, cx: &mut Context<Self>) {
        // The caret goes as far on as the placeholder is long, and the selection stays.
        let caret = self.position_of((start + PLACEHOLDER.len()).min(self.document.len_chars()));
        let kept = self.save_position(cx);
        self.put_own_caret(self.own_caret().with_caret(caret));
        self.change_folds(false, |now| *now = folds, cx);
        self.restore_position(kept, cx);
    }

    /// Follows an edit, and keeps it for other views of the text.
    pub(super) fn folds_changed(&mut self, before: ropey::Rope, start: usize, end: usize, inserted: usize) {
        self.folding.saved_caret = None;
        self.folding.kept.clear();
        if self.kind == EditorKind::MainEditor && self.embedded.is_none() {
            self.folding.edits.push_back((before, start, end, inserted));
            if self.folding.edits.len() > KNOWN_EDITS {
                self.folding.edits.pop_front();
            }
        }
    }

    /// The regions of this view once it has the text of `source`: its own, moved by what was edited there, or that one's for a
    /// new view.
    pub(super) fn synced_folds(&mut self, source: &Self) -> Folds {
        if !matches!(self.kind, EditorKind::MainEditor | EditorKind::Diff) || source.kind != EditorKind::MainEditor {
            return Folds::default();
        }
        let own = self.document.rope();
        if self.folding.applied || !self.layout.folds.is_empty() {
            if let Some(edits) = source.edits_since(own) {
                let mut folds = self.layout.folds.clone();
                edits.into_iter().for_each(|(range, inserted)| folds.edit(range.start, range.end, inserted));
                return folds;
            }
        }
        // A comparison has its own (`isAutoCodeFoldingEnabled`).
        if self.kind == EditorKind::Diff {
            return Folds::default();
        }
        self.folding.applied = source.folding.applied;
        source.layout.folds.clone()
    }

    /// What was edited since the text was `before`, if that is known: the characters replaced, and by how many.
    pub(super) fn edits_since(&self, before: &ropey::Rope) -> Option<Vec<(Range<usize>, usize)>> {
        if before.is_instance(self.document.rope()) {
            return Some(Vec::new());
        }
        let first = self.folding.edits.iter().position(|edit| edit.0.is_instance(before))?;
        Some(self.folding.edits.range(first..).map(|(_, start, end, inserted)| (*start..*end, *inserted)).collect())
    }

    /// The region whose placeholder is at a point in the window (`getFoldingPlaceholderAt`).
    pub(super) fn placeholder_at(&self, at: Point<Pixels>, window: &Window, cx: &App) -> Option<Range<usize>> {
        let bounds = self.painted.get();
        let view = self.projection(cx)?;
        if !bounds.contains(&at) || at.x < self.text_left(bounds, &self.gutter(cx), cx) {
            return None;
        }
        let row = ((at.y - bounds.origin.y + self.scroll.y) / self.metrics(cx).line_height_px()).floor() as usize;
        if row >= view.doc.line_count() {
            return None;
        }
        let start = view.doc.char_index(row, 0);
        let shown = view.placeholders(start..start + view.doc.line_len(row));
        let found = shown.into_iter().find(|(_, shown)| {
            let x = |at: usize| {
                let (line, column) = view.doc.position_of(at);
                self.x_of(Position { line, column }, window, cx)
            };
            x(shown.start) <= at.x && at.x < x(shown.end)
        });
        found.map(|(range, _)| range)
    }

    /// A press with the left button.
    pub(super) fn press_placeholder(&mut self, at: Point<Pixels>, window: &Window, cx: &App) {
        self.folding.pressed = self.placeholder_at(at, window, cx);
    }

    /// The left button was let go: expands the region if it was pressed on its placeholder too.
    pub(super) fn release_placeholder(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(pressed) = self.folding.pressed.take() else { return };
        if self.placeholder_at(at, window, cx).as_ref() == Some(&pressed) {
            self.expand_exactly(&pressed, false, cx);
        }
    }

    fn expand_exactly(&mut self, range: &Range<usize>, collapsed: bool, cx: &mut Context<Self>) {
        let set =
            |folds: &mut Folds| folds.0.iter_mut().filter(|region| region.range == *range).for_each(|region| region.collapsed = collapsed);
        self.change_folds(false, set, cx);
    }

    /// `processMousePressed` on an arrow: with Alt, the regions in its one too. A collapsed region's arrow stays under the mouse.
    fn press_arrow(&mut self, arrow: &Arrow, alt: bool, cx: &mut Context<Self>) {
        let collapse = arrow.kind != ArrowKind::Collapsed;
        if alt {
            let change = |folds: &mut Folds| folds.set(&folds.within(&arrow.range), collapse);
            self.change_folds(false, change, cx);
        } else {
            self.expand_exactly(&arrow.range, collapse, cx);
        }
        if collapse {
            let start = self.position_of(arrow.range.start);
            let row = self.projection(cx).map_or(start, |view| view.visual(start)).line;
            self.scroll.y += self.metrics(cx).line_height_px() * (row as f32 - arrow.row as f32);
            self.clamp_scroll(cx);
        }
    }

    /// `EditorGutterComponentImpl.onHover`.
    pub(super) fn on_gutter_hover(&mut self, inside: bool, cx: &mut Context<Self>) {
        let shown = inside || !CodeFoldingSettings::get(cx).arrows_on_hover;
        if self.folding.arrows.set(shown, Instant::now()) {
            cx.notify();
        }
    }

    pub(super) fn on_folding_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.painted.get();
        let width = px(self.gutter(cx).width);
        let inside = if self.mirrored { event.position.x >= bounds.right() - width } else { event.position.x < bounds.left() + width };
        self.on_gutter_hover(inside, cx);
        if event.pressed_button.is_some() {
            return;
        }
        let over = if inside { None } else { self.placeholder_at(event.position, window, cx) };
        self.hover_placeholder(over, window, cx);
    }

    /// `FoldingPopupManager.mouseMoved`.
    fn hover_placeholder(&mut self, over: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = over else { return self.close_folded_text(cx) };
        if self.folding.popup.as_ref().is_some_and(|popup| popup.range == range && popup.shown) {
            return;
        }
        let delay = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(POPUP_DELAY).await;
            this.update(cx, |this, cx| {
                if let Some(popup) = &mut this.folding.popup {
                    (popup.shown, popup.scroll) = (true, this.scroll);
                    cx.notify();
                }
            })
            .ok();
        });
        let (this, owner) = (cx.weak_entity(), window.window_handle());
        let keys = cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle() == owner {
                this.update(cx, |this, cx| this.close_folded_text(cx)).ok();
            }
        });
        self.folding.popup = Some(FoldedText { range, scroll: self.scroll, shown: false, _delay: delay, _keys: keys });
    }

    pub(super) fn close_folded_text(&mut self, cx: &mut Context<Self>) {
        if self.folding.popup.take().is_some_and(|popup| popup.shown) {
            cx.notify();
        }
    }

    /// The whole lines of what is folded, with their gutter, under the row with its placeholder, over the frame
    /// (`EditorFragmentHint.showAt`).
    pub(super) fn render_folded_text(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let popup = self.folding.popup.as_ref().filter(|popup| popup.shown)?;
        if popup.scroll != self.scroll || self.layout.folds.collapsed_at(popup.range.start) != Some(popup.range.clone()) {
            self.folding.popup = None;
            return None;
        }
        let range = popup.range.clone();
        let line_height = self.metrics(cx).line_height as f32;
        let bounds = self.painted.get();
        let origin = bounds.origin.map(f32::from);
        let (start, end) = (self.position_of(range.start), self.position_of(range.end));
        let row = self.projection(cx).map_or(start, |view| view.visual(start)).line;
        let y = origin.y + (row + 1) as f32 * line_height - f32::from(self.scroll.y);
        let viewport = window.viewport_size().map(f32::from);
        // As many lines as there is room for.
        let room = ((viewport.height - y) / line_height).max(0.) as usize;
        let last = end.line.min(start.line + room);

        // The text with nothing folded.
        let unnumbered = self.unnumbered_lines(&(0..usize::MAX));
        let folds = std::mem::take(&mut self.layout.folds);
        let cache = self.layout.take_cache();
        let view = self.projection(cx);
        let visual = |line, column| {
            let place = Position { line, column };
            view.as_ref().map_or(place, |view| view.visual(place)).line
        };
        let (first_row, last_row) = (visual(start.line, 0), visual(last, usize::MAX));
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let (metrics, (font, size)) = (self.metrics(cx), self.font(cx));
        let gutter = self.gutter(cx);
        let widest = (first_row..=last_row)
            .map(|row| {
                let length = document.line_len(row);
                f32::from(x_for_column(document, row, length, &metrics, font.clone(), size, self.gaps(row, cx), window))
            })
            .fold(0., f32::max);
        // `getMaxWidthInRange` with the text's inset, and `EditorUtil.getSpaceWidth(Font.PLAIN)`.
        let inset = if self.mirrored { f32::from(mirrored_text_inset(cx)) } else { 0. };
        let text_width = inset + widest.trunc() + metrics.space_width.round();
        let width = gutter.width + text_width;
        let height = (last_row + 1 - first_row) as f32 * line_height;
        let scroll = std::mem::replace(&mut self.scroll, point(px(0.), px(first_row as f32 * line_height)));
        let mut frame = self.frame(window, cx);
        let icons = self.gutter_icons(&gutter, cx);
        self.scroll = scroll;
        self.layout.folds = folds;
        self.layout.put_cache(cache);
        frame.thumbnail = true;
        // `setCaretVisible(false)`.
        frame.caret_visible = false;
        frame.unnumbered = unnumbered;

        let theme = cx.theme();
        let background = theme.scheme_color("CARET_ROW_COLOR").unwrap_or_else(|| jolt_ui::current_theme::editor::background(theme));
        let border = theme.scheme_color("SELECTED_TEARLINE_COLOR");
        let around = 2. * (LINE_BORDER + EMPTY_BORDER);
        // `adjustHintPosition`: moved to the left where it would pass the frame's right edge.
        let x = (origin.x - LINE_BORDER - EMPTY_BORDER).min(viewport.width - width - around).max(0.);
        let content = div().relative().w(px(width)).h(px(height)).overflow_hidden();
        let content = if self.mirrored {
            // `ImageComponent`: the gutter's image comes first in any editor.
            let part = |left: f32, width: f32| div().absolute().left(px(left)).top_0().w(px(width)).h_full().overflow_hidden();
            let whole = || div().absolute().top_0().w(px(width)).h_full();
            let beside = whole().right_0().child(frame.clone().canvas(gutter, false)).children(icons);
            let text = whole().left_0().child(frame.canvas(gutter, false));
            content.child(part(0., gutter.width).child(beside)).child(part(gutter.width, text_width).child(text))
        } else {
            content.child(frame.canvas(gutter, false)).children(icons)
        };
        let hint = div().absolute().left(px(x)).top(px(y)).p(px(EMPTY_BORDER)).bg(background).border(px(LINE_BORDER)).child(content);
        let hint = hint.when_some(border, |hint, border| hint.border_color(border)).cursor_default();
        // Placed in the window, not in the editor.
        Some(gpui::deferred(gpui::anchored().position(point(px(0.), px(0.))).child(div().size_0().child(hint))).into_any_element())
    }

    /// Whether the editor has the arrows' area (`isFoldingOutlineShown`), which it never has in presentation mode.
    pub(super) fn has_arrows(&self, cx: &App) -> bool {
        match self.kind {
            EditorKind::MainEditor => {
                self.embedded.is_none() && CodeFoldingSettings::get(cx).arrows && !jolt_ui::ide_scale::is_presentation_mode(cx)
            }
            // `DiffUtil.setFoldingModelSupport`.
            EditorKind::Diff => true,
            _ => false,
        }
    }

    /// `doPaintFoldingTree`.
    pub(super) fn fold_arrows(&mut self, gutter: &GutterLayout, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if self.layout.folds.is_empty() || !self.has_arrows(cx) {
            return Vec::new();
        }
        let settings = CodeFoldingSettings::get(cx);
        if !settings.arrows_on_hover {
            self.folding.arrows = Fade { shown: true, ..Fade::default() };
        }
        let alpha = self.folding.arrows.value(Instant::now());
        if alpha == f32::from(u8::from(self.folding.arrows.shown)) {
            self.folding.arrows.since = None;
        } else {
            window.request_animation_frame();
        }
        let line_height = self.metrics(cx).line_height;
        let view = self.projection(cx);
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let rows = document.line_count() - 1;
        let first = ((self.scroll.y / px(line_height as f32)).floor().max(0.) as usize).min(rows);
        let last = (((self.scroll.y + self.painted.get().size.height) / px(line_height as f32)).ceil() as usize).min(rows);
        let logical = |line, column| {
            let place = Position { line, column };
            self.char_index(view.as_ref().map_or(place, |view| view.logical(place)))
        };
        let shown = logical(first, 0)..logical(last, document.line_len(last));
        let row = |offset: usize| {
            let place = self.position_of(offset);
            view.as_ref().map_or(place, |view| view.visual(place)).line
        };
        let arrows = self.layout.folds.arrows(shown, settings.bottom_arrows, |offset| self.document.position_of(offset).0, row);
        let scale = self.gutter_scale(cx);
        let (size, (left, width)) = (scale.icon(ARROW_SIZE), gutter.folding_area());
        // `getFoldingIconY`.
        let inset = ((line_height as f32 - scale.icon_width(ARROW_SIZE)) / 2. + 0.5).floor();
        let mirrored = self.mirrored;
        let arrows = arrows.into_iter().filter(|arrow| (first..=last).contains(&arrow.row)).map(|arrow| {
            let (path, alpha) = match arrow.kind {
                ArrowKind::Collapsed => ("expui/gutter/unfold.svg", 1.),
                ArrowKind::Top => ("expui/gutter/fold.svg", alpha),
                ArrowKind::Bottom => ("expui/gutter/foldBottom.svg", alpha),
            };
            let top = px((arrow.row as i32 * line_height) as f32) - self.scroll.y;
            div()
                .id(("fold-arrow", arrow.row))
                .absolute()
                .top(top)
                .map(|d| if mirrored { d.right(px(left)) } else { d.left(px(left)) })
                .w(px(width))
                .h(px(line_height as f32))
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .map(|d| if mirrored { d.right_0() } else { d.left_0() })
                        .top(px(inset))
                        .size(px(size))
                        .opacity(alpha)
                        .child(jolt_ui::icon(path).size(px(size)).mirrored(mirrored)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.press_arrow(&arrow, event.modifiers.alt, cx);
                        cx.stop_propagation();
                    }),
                )
                .into_any_element()
        });
        arrows.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(range: Range<usize>) -> (FoldingRange, bool) {
        (FoldingRange { range, kind: None, placeholder: None }, false)
    }

    fn folds(ranges: &[Range<usize>]) -> Folds {
        let mut folds = Folds::default();
        folds.update(ranges.iter().cloned().map(found).collect(), None, 0);
        folds
    }

    fn collapsed(folds: &Folds) -> Vec<Range<usize>> {
        folds.0.iter().filter(|region| region.collapsed).map(|region| region.range.clone()).collect()
    }

    #[test]
    fn regions_are_apart_or_in_each_other() {
        let ranges = folds(&[0..10, 2..5, 5..8, 4..12, 0..10, 20..30]).0.into_iter().map(|region| region.range);
        assert_eq!(ranges.collect::<Vec<_>>(), [0..10, 2..5, 5..8, 20..30]);
    }

    #[test]
    fn the_last_to_start_and_end_comes_first() {
        let folds = folds(&[0..20, 5..10, 5..15, 5..8, 12..14]);
        let at = |offset: usize| folds.at(offset).into_iter().map(|at| folds.0[at].range.clone()).collect::<Vec<_>>();
        assert_eq!(at(7), [5..15, 5..10, 5..8, 0..20]);
        assert_eq!(at(15), [5..15, 0..20]);
    }

    #[test]
    fn only_the_outermost_collapsed_ones_show() {
        let mut folds = folds(&[0..10, 0..5, 2..4, 6..9, 20..30]);
        folds.set(&[0, 1, 2, 3, 4], true);
        assert_eq!(folds.outermost().map(|region| region.range.clone()).collect::<Vec<_>>(), [0..10, 20..30]);
        assert_eq!(folds.collapsed_at(3), Some(0..10));
        assert_eq!(folds.across(10, false), Some(0));
        assert!(folds.reveal(3));
        assert_eq!(collapsed(&folds), [6..9, 20..30]);
        assert!(!folds.reveal(6));
    }

    #[test]
    fn folded_text_joins_lines() {
        let doc = Document::from_text("one\ntwo\nthree\nfour\nfive");
        // "wo\nth" and "ree\nfo", side by side in the third line, and "one" in its own.
        let mut folds = folds(&[0..3, 5..10, 10..16]);
        assert_eq!(folds.joined_lines(&doc, (1, 1)), (1, 1));
        folds.set(&[0, 1, 2], true);
        assert_eq!(folds.joined_lines(&doc, (0, 0)), (0, 0));
        for line in 1..=3 {
            assert_eq!(folds.joined_lines(&doc, (line, line)), (1, 3), "line {line}");
        }
        assert_eq!(folds.joined_lines(&doc, (0, 2)), (0, 3));
        assert_eq!(folds.joined_lines(&doc, (4, 4)), (4, 4));
        // A selection's end right before folded text stays there.
        assert_eq!([folds.whole(6..12), folds.whole(4..5), folds.whole(4..6)], [5..16, 4..5, 4..10]);
    }

    #[test]
    fn levels() {
        let ranges = [0..100, 10..50, 20..30, 60..90, 200..300, 210..220];
        let mut all = folds(&ranges);
        all.expand_to_level(1, None);
        assert_eq!(collapsed(&all), [10..50, 60..90, 210..220]);
        // Those of a deeper level stay as they are.
        all.expand_to_level(2, None);
        assert_eq!(collapsed(&all), [20..30]);
        let mut one = folds(&ranges);
        one.expand_to_level(1, Some(0));
        assert_eq!(collapsed(&one), [10..50, 60..90]);
    }

    #[test]
    fn expanding_all_leaves_the_defaults_at_first() {
        let mut folds = Folds::default();
        let import = FoldingRange { range: 0..5, kind: Some(FoldingKind::Imports), placeholder: None };
        folds.update(vec![(import, true), found(10..20)], Some(30..40), 30);
        assert_eq!(collapsed(&folds), [0..5]);
        folds.set_all(true, None);
        folds.set_all(false, None);
        assert_eq!(collapsed(&folds), [0..5]);
        folds.set_all(false, None);
        assert!(collapsed(&folds).is_empty());
        folds.set_all(true, Some(8..25));
        assert_eq!(collapsed(&folds), [10..20]);
    }

    #[test]
    fn a_region_found_again_stays_collapsed() {
        let mut all = folds(&[0..10, 20..30, 40..50]);
        all.set(&[0, 1, 2], true);
        // One end moved of the first; the second is the same; nothing of the third is left.
        all.update([0..12, 20..30, 41..52].into_iter().map(found).collect(), None, 60);
        assert_eq!(collapsed(&all), [0..12, 20..30]);
        // Not around the caret.
        all.update([0..14, 20..30].into_iter().map(found).collect(), None, 13);
        assert_eq!(collapsed(&all), [20..30]);
    }

    #[test]
    fn regions_follow_edits() {
        let mut folds = folds(&[0..10, 2..5, 20..30]);
        folds.edit(3, 4, 5);
        assert_eq!(folds.0.iter().map(|region| region.range.clone()).collect::<Vec<_>>(), [0..14, 2..9, 24..34]);
        folds.edit(12, 26, 0);
        assert_eq!(folds.0.iter().map(|region| region.range.clone()).collect::<Vec<_>>(), [2..9]);
    }

    #[test]
    fn arrows_of_the_shortest_regions() {
        // Ten characters in a line.
        let line = |offset: usize| offset / 10;
        let mut folds = folds(&[5..95, 8..45, 12..15, 50..85]);
        let shown = |folds: &Folds, endings| {
            let arrows = folds.arrows(0..100, endings, line, line).into_iter();
            arrows.map(|arrow| (arrow.row, arrow.kind, arrow.range.start)).collect::<Vec<_>>()
        };
        assert_eq!(shown(&folds, false), [(0, ArrowKind::Top, 8), (5, ArrowKind::Top, 50)]);
        let bottom = ArrowKind::Bottom;
        assert_eq!(shown(&folds, true), [(0, ArrowKind::Top, 8), (4, bottom, 8), (5, ArrowKind::Top, 50), (8, bottom, 50), (9, bottom, 5)]);
        folds.set(&[0], true);
        assert_eq!(shown(&folds, true), [(0, ArrowKind::Collapsed, 5)]);
    }

    #[test]
    fn arrows_fade() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut fade = Fade::default();
        assert!(fade.set(true, start) && !fade.set(true, start));
        assert_eq!((fade.value(start), fade.value(at(65)), fade.value(at(130))), (0., 0.5, 1.));
        // Hidden whole after a delay, or at once from half way.
        fade.set(false, at(200));
        assert_eq!((fade.value(at(340)), fade.value(at(415)), fade.value(at(490))), (1., 0.5, 0.));
        fade.set(true, at(415));
        assert_eq!(fade.value(at(480)), 1.);
    }
}
