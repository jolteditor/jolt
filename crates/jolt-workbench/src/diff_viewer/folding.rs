// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/util/FoldingModelSupport.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java (MyFoldingModel)
// - platform/diff-impl/src/com/intellij/diff/util/DiffDividerDrawUtil.java (paintSeparators)

//! The lines without changes that a comparison folds, on both sides together. Each stretch of them has up to three folds, one in
//! another, each of which leaves more lines around the changes: a click on what is folded shows some more.

use jolt_editor::UnchangedFold;
use jolt_editor::diff_line_separator::{connector_line, connector_paint, wave_color};
use jolt_ui::java2d::{self, Paint, Segment};

use super::*;

/// How many times the lines around a change each of the folds of a stretch leaves (`getRangeShift`).
const SHIFTS: [usize; 3] = [1, 2, 4];

/// The lines of each side in one fold; none on a side with less than two (`Data.Block`).
type Block = [Option<Range<usize>>; 2];

/// The folds between the changes, the outer ones of a stretch before those in them (`FoldingBuilderBase.build`).
fn stretches(changes: &[Change], counts: [usize; 2], around: usize) -> Vec<Vec<Block>> {
    let mut found = Vec::new();
    let mut before: Option<&Change> = None;
    for after in changes.iter().map(Some).chain([None]) {
        let block = |times: usize| {
            let shift = around * times;
            let lines = [0, 1].map(|side| {
                let count = counts[side];
                let start = before.map_or(0, |change| (change.lines[side].end + shift).min(count));
                let end = after.map_or(count, |change| change.lines[side].start.saturating_sub(shift).min(count));
                (end >= start + 2).then_some(start..end)
            });
            lines.iter().any(Option::is_some).then_some(lines)
        };
        let blocks: Vec<_> = SHIFTS.into_iter().filter_map(block).collect();
        if !blocks.is_empty() {
            found.push(blocks);
        }
        before = after;
    }
    found
}

/// The largest expanded and the largest collapsed lines of a stretch (`FoldedGroupState`).
#[derive(Clone, Debug, PartialEq)]
struct StretchState {
    expanded: Option<Range<usize>>,
    collapsed: Option<Range<usize>>,
}

/// What was folded, for when the texts are compared again or the file is shown again (`FoldingCache`).
#[derive(Clone, Debug, PartialEq)]
pub struct FoldStates {
    expand_by_default: bool,
    sides: [Vec<StretchState>; 2],
}

/// Tells folds in the order they are made in whether they are expanded (`ExpandSuggester`).
struct Suggester<'a> {
    kept: Option<&'a FoldStates>,
    default: bool,
    /// The stretch looked at last on each side.
    at: [usize; 2],
}

impl<'a> Suggester<'a> {
    fn new(kept: Option<&'a FoldStates>, default: bool) -> Self {
        Self { kept: kept.filter(|kept| kept.expand_by_default == default), default, at: [0; 2] }
    }

    fn is_expanded(&mut self, block: &Block) -> bool {
        let mut state = None;
        for (side, lines) in block.iter().enumerate() {
            let Some(own) = lines.as_ref().and_then(|lines| self.kept_state(side, lines)) else { continue };
            if *state.get_or_insert(own) != own {
                return self.default;
            }
        }
        state.unwrap_or(self.default)
    }

    /// `getCachedExpanded`.
    fn kept_state(&mut self, side: usize, lines: &Range<usize>) -> Option<bool> {
        let covers = |own: &Range<usize>| own.start <= lines.start && lines.end <= own.end;
        let states = &self.kept?.sides[side];
        while let Some(state) = states.get(self.at[side]) {
            let own = state.expanded.as_ref().or(state.collapsed.as_ref())?;
            if own.end > lines.start {
                if covers(own) {
                    return Some(!state.collapsed.as_ref().is_some_and(covers));
                }
                if own.start >= lines.start {
                    return None;
                }
            }
            self.at[side] += 1;
        }
        None
    }
}

/// A viewer's folds.
#[derive(Default)]
pub(super) struct UnchangedFolds {
    /// The folds of each stretch, by the ids they have in the editors.
    stretches: Vec<Range<usize>>,
    /// Whether each is collapsed on each side, as last seen.
    seen: [Vec<Option<bool>>; 2],
    /// The one under the mouse, and on which side that is.
    hovered: Option<(usize, usize)>,
    /// How the file's folds were left.
    kept: Option<FoldStates>,
}

/// The wavy line from one side to the other, by the lines' tops in the editors.
pub(super) struct Connector {
    tops: [f32; 2],
    line_height: f32,
    is_hovered: bool,
    color: Hsla,
}

impl Connector {
    pub fn paint(&self, area: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let path = connector_line(f32::from(area.size.width), self.tops[0], self.tops[1], self.line_height);
        let path: Vec<Segment> = path.into_iter().map(|segment| translated(segment, area.origin.x.into(), area.origin.y.into())).collect();
        let paint: Paint = connector_paint(self.color, self.is_hovered);
        java2d::paint_path(&path, paint, area, window, cx);
    }
}

impl SimpleDiffViewer {
    /// Folds what has no changes, as what there was before is (`FoldingModelSupport.updateContext`, `install`).
    pub(super) fn install_folds(&mut self, cx: &mut Context<Self>) {
        self.folds.kept = self.fold_states(cx);
        let settings = TextDiffSettings::get(cx);
        let is_compared = !self.too_big && self.policies.compares();
        let documents = self.editors.each_ref().map(|editor| editor.read(cx).document().clone());
        let found = match settings.context_range.filter(|_| is_compared) {
            Some(around) => stretches(&self.changes, documents.each_ref().map(|document| document.line_count().max(1)), around),
            None => Vec::new(),
        };
        let had_none = self.folds.stretches.is_empty();
        self.folds.stretches.clear();
        self.folds.hovered = None;
        if found.is_empty() && had_none {
            return;
        }
        // `runBatchFoldingOperationDoNotCollapseCaret`: in the editor in use, its caret stays where it shows.
        let focused = self.editors.each_ref().map(|editor| {
            let handle = editor.read(cx).focus_handle(cx);
            cx.with_window(editor.entity_id(), |window, cx| jolt_ui::popup_window::contains_focus(&handle, window, cx)).unwrap_or(false)
        });
        let kept = self.folds.kept.take();
        let mut suggester = Suggester::new(kept.as_ref(), settings.expand_by_default);
        let mut sides: [Vec<UnchangedFold>; 2] = Default::default();
        let mut id = 0;
        for blocks in found {
            let first = id;
            for block in blocks {
                let is_expanded = suggester.is_expanded(&block);
                let ranges = [0, 1].map(|side| block[side].clone().map(|lines| lines_range(&documents[side], lines)));
                let is_blocked = (0..2).any(|side| {
                    focused[side] && ranges[side].as_ref().is_some_and(|range| self.editors[side].read(cx).has_caret_within(range))
                });
                for (side, range) in ranges.into_iter().enumerate() {
                    sides[side].extend(range.map(|range| UnchangedFold { id, range, collapsed: !is_expanded && !is_blocked }));
                }
                id += 1;
            }
            self.folds.stretches.push(first..id);
        }
        self.folds.kept = kept;
        let mut sides = sides.into_iter();
        self.change_folds(
            &[0, 1],
            |editors, cx| {
                for (editor, folds) in editors.iter().zip(&mut sides) {
                    editor.update(cx, |editor, cx| {
                        editor.set_hovered_unchanged(None, cx);
                        editor.set_unchanged_folds(folds, cx);
                    });
                }
            },
            cx,
        );
    }

    /// Changes folds of these sides, whose views then stay where they are; of both sides', the right one's for certain
    /// (`runBatchOperation`: its is the outer one of the two operations). The view of another side scrolls along.
    fn change_folds(&mut self, sides: &[usize], change: impl FnOnce(&[Entity<Editor>; 2], &mut App), cx: &mut Context<Self>) {
        let was_syncing = std::mem::replace(&mut self.syncing, true);
        let kept: Vec<_> = sides.iter().map(|side| (*side, self.editors[*side].read(cx).view_position(cx))).collect();
        change(&self.editors, cx);
        self.syncing = was_syncing;
        self.see_folds(cx);
        for (side, kept) in kept {
            self.editors[side].update(cx, |editor, cx| editor.restore_view_position(kept, cx));
            self.visible_area_changed(side, cx);
        }
        cx.notify();
    }

    fn states_of(&self, side: usize, cx: &App) -> Vec<Option<bool>> {
        let count = self.folds.stretches.last().map_or(0, |last| last.end);
        let mut states = vec![None; count];
        for fold in self.editors[side].read(cx).unchanged_folds() {
            if let Some(state) = states.get_mut(fold.id) {
                *state = Some(fold.collapsed);
            }
        }
        states
    }

    fn see_folds(&mut self, cx: &App) {
        self.folds.seen = [0, 1].map(|side| self.states_of(side, cx));
    }

    /// `FoldedBlock.setExpanded`, of those with these ids.
    fn set_folded(&mut self, sides: &[usize], collapsed: impl Fn(usize) -> Option<bool>, cx: &mut Context<Self>) {
        self.change_folds(
            sides,
            |editors, cx| {
                for side in sides {
                    editors[*side].update(cx, |editor, cx| {
                        let mut folds = editor.unchanged_folds();
                        folds.iter_mut().for_each(|fold| fold.collapsed = collapsed(fold.id).unwrap_or(fold.collapsed));
                        editor.set_unchanged_folds(folds, cx);
                    });
                }
            },
            cx,
        );
    }

    /// What was folded or shown on one side, by its keys or its gutter's arrows, is so on the other too (`MyFoldingListener`).
    pub(super) fn follow_folds(&mut self, side: usize, cx: &mut Context<Self>) {
        if self.folds.stretches.is_empty() || self.syncing {
            return;
        }
        let states = self.states_of(side, cx);
        if states == self.folds.seen[side] {
            return;
        }
        let changed: Vec<_> = states.iter().zip(&self.folds.seen[side]).map(|(now, before)| now.filter(|_| now != before)).collect();
        self.set_folded(&[1 - side], |id| changed.get(id).copied().flatten(), cx);
    }

    /// `expandAll`: the left side's first.
    pub fn expand_unchanged(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if self.folds.stretches.is_empty() {
            return;
        }
        for side in 0..2 {
            self.set_folded(&[side], |_| Some(!expanded), cx);
        }
    }

    /// The mouse is over what is folded on a side, or no longer (`updateHoveredBlock`).
    pub(super) fn hover_unchanged(&mut self, side: usize, hovered: Option<usize>, cx: &mut Context<Self>) {
        // The side that it comes to may tell so before the one that it leaves.
        if hovered.is_none() && self.folds.hovered.is_some_and(|(other, _)| other != side) {
            return;
        }
        self.folds.hovered = hovered.map(|id| (side, id));
        for editor in &self.editors {
            editor.update(cx, |editor, cx| editor.set_hovered_unchanged(hovered, cx));
        }
        cx.notify();
    }

    /// A click on it (`HoveredBlockEditorMouseMotionListener.mouseClicked`).
    pub(super) fn click_unchanged(&mut self, clicked: usize, cx: &mut Context<Self>) {
        self.set_folded(&[0, 1], |id| (id == clicked).then_some(false), cx);
    }

    /// How the folds are, or were left if there are none yet (`updateContext`, `getFoldingCache`).
    pub fn fold_states(&self, cx: &App) -> Option<FoldStates> {
        if self.folds.stretches.is_empty() {
            return self.folds.kept.clone();
        }
        let sides = [0, 1].map(|side| {
            let editor = self.editors[side].read(cx);
            let folds = editor.unchanged_folds();
            let line = |offset: usize| editor.document().position_of(offset).0;
            let lines = |fold: &UnchangedFold| line(fold.range.start)..line(fold.range.end) + 1;
            let state = |ids: &Range<usize>| {
                let own = || folds.iter().filter(|fold| ids.contains(&fold.id));
                let collapsed = own().find(|fold| fold.collapsed);
                let expanded = own().next().filter(|fold| !fold.collapsed);
                (expanded.is_some() || collapsed.is_some())
                    .then(|| StretchState { expanded: expanded.map(lines), collapsed: collapsed.map(lines) })
            };
            self.folds.stretches.iter().filter_map(state).collect()
        });
        Some(FoldStates { expand_by_default: TextDiffSettings::get(cx).expand_by_default, sides })
    }

    /// Has the first comparison fold as was left.
    pub fn set_fold_states(&mut self, states: Option<FoldStates>) {
        self.folds.kept = states;
    }

    /// The wavy lines over the divider: of each stretch folded on both sides (`MyPaintable.process`).
    pub(super) fn connectors(&self, cx: &App) -> Vec<Connector> {
        if self.folds.stretches.is_empty() {
            return Vec::new();
        }
        let editors = self.editors.each_ref().map(|editor| editor.read(cx));
        let folds = editors.each_ref().map(|editor| editor.unchanged_folds());
        let heights = editors.each_ref().map(|editor| f32::from(editor.painted_bounds().size.height));
        let line_height = f32::from(editors[0].line_height(cx));
        let color = wave_color(&editors[0].color_scheme(cx));
        let mut found = Vec::new();
        for stretch in &self.folds.stretches {
            let start = |side: usize, id: usize| {
                let folds: &Vec<UnchangedFold> = &folds[side];
                folds.iter().find(|fold| fold.id == id && fold.collapsed).map(|fold| fold.range.start)
            };
            let Some((id, starts)) = stretch.clone().find_map(|id| Some((id, [start(0, id)?, start(1, id)?]))) else { continue };
            let tops = [0, 1].map(|side| {
                let line = editors[side].document().position_of(starts[side]).0;
                f32::from(editors[side].line_y(line, true, cx))
            });
            if tops.iter().all(|top| *top < -line_height) {
                continue;
            }
            if (0..2).all(|side| tops[side] > heights[side]) {
                break;
            }
            found.push(Connector { tops, line_height, is_hovered: self.folds.hovered.is_some_and(|(_, over)| over == id), color });
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::partial_changes::Taken;

    fn change(left: Range<usize>, right: Range<usize>) -> Change {
        Change { lines: [left, right], offsets: [0..0, 0..0], inner: None, taken: Taken::All }
    }

    #[test]
    fn folds_what_is_between_changes() {
        let changes = [change(10..12, 10..11), change(30..30, 29..31)];
        let found = stretches(&changes, [34, 35], 2);
        let same = |lines: Range<usize>| [Some(lines.clone()), Some(lines)];
        assert_eq!(found[0], [same(0..8), same(0..6), same(0..2)]);
        assert_eq!(found[1], [[Some(14..28), Some(13..27)], [Some(16..26), Some(15..25)], [Some(20..22), Some(19..21)]]);
        assert_eq!(found[2], [[Some(32..34), Some(33..35)]]);
        assert_eq!(found.len(), 3);
        // Without a change, all of it.
        assert_eq!(stretches(&[], [5, 5], 4), [[same(0..5), same(0..5), same(0..5)]]);
        assert!(stretches(&[], [1, 1], 4).is_empty());
        // One side may have too few lines, with lines that are left out.
        assert_eq!(stretches(&[change(0..1, 0..1), change(6..7, 4..5)], [7, 5], 1), [[[Some(2..5), None]]]);
    }

    #[test]
    fn stays_as_it_was_left() {
        let state = |expanded: Option<Range<usize>>, collapsed: Option<Range<usize>>| StretchState { expanded, collapsed };
        let side = vec![state(Some(0..20), Some(0..16)), state(None, Some(40..60))];
        let kept = FoldStates { expand_by_default: true, sides: [side.clone(), side] };
        let block = |lines: Range<usize>| [Some(lines.clone()), Some(lines)];
        let mut suggester = Suggester::new(Some(&kept), true);
        // More than was folded; that; the one in it.
        assert!(suggester.is_expanded(&block(0..18)));
        assert!(!suggester.is_expanded(&block(0..16)));
        assert!(!suggester.is_expanded(&block(0..8)));
        // Lines that were in none, then those of the second stretch.
        assert!(suggester.is_expanded(&block(30..45)));
        assert!(!suggester.is_expanded(&block(44..56)));
        // The sides were folded in other ways, or the option is another.
        let mut suggester = Suggester::new(Some(&kept), true);
        assert!(suggester.is_expanded(&[Some(0..18), Some(42..50)]));
        assert!(!Suggester::new(Some(&kept), false).is_expanded(&block(0..18)));
    }
}
