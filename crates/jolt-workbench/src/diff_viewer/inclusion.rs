// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/LocalTrackerDiffUtil.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/SimpleLocalChangeListDiffViewer.kt

//! Which changes of a comparison the commit takes: the boxes beside them and the actions on what is selected.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, Pixels, Point,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, div, px,
};
use jolt_editor::markup::{ADDITIONAL_SYNTAX_LAYER, AreaBar, GutterIcon, RangeHighlighter, TargetArea, lines_area};
use jolt_ui::ActiveTheme as _;
use jolt_ui::editor_hint::GutterTooltip;
use jolt_ui::popup_menu::ActionShortcuts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::{Change, ChangeList, GUTTER_ICON_SIZE, LINE_MARKER_LAYER, SimpleDiffViewer, text};
use crate::partial_changes::{FileInclusion, PartialChanges, Taken, lines_of, runs, touches};

const CHECK_BOX: &str = "expui/diff/gutterCheckBox@14x14.svg";
const CHECK_BOX_SELECTED: &str = "expui/diff/gutterCheckBoxSelected@14x14.svg";
const CHECK_BOX_INDETERMINATE: &str = "expui/diff/gutterCheckBoxIndeterminate@14x14.svg";
/// Turns the box of the selected changes on or off.
pub const INCLUDE_WHOLE: &str = "Vcs.Diff.IncludeWholeChangedLinesIntoCommit";
/// Include the selected lines, or leave them out.
pub const INCLUDE: [(&str, bool); 2] =
    [("Vcs.Diff.IncludeChangedLinesIntoCommit", true), ("Vcs.Diff.ExcludeChangedLinesFromCommit", false)];

/// Lines the commit includes or leaves out as one (`LocalTrackerDiffUtil.ToggleableLineRange`), with the changes in them.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ToggleableRange {
    pub lines: [Range<usize>; 2],
    changes: Vec<Change>,
    pub taken: Taken,
    /// The right side's line with its check box (`getSingleCheckBoxLine`).
    pub check_box: usize,
    /// Whether a bar shows how far it goes, as its changes don't (`shouldShowToggleAreaThumb`).
    pub bar: bool,
}

impl ToggleableRange {
    pub fn new(range: jolt_diff::Range, changes: Vec<Change>) -> Self {
        let lines = [range.start1..range.end1, range.start2..range.end2];
        // The changes come in order, so they cover it if each starts where the one before ends.
        let covered = |side: usize| {
            let mut line = lines[side].start;
            for change in changes.iter().map(|change| &change.lines[side]).filter(|lines| !lines.is_empty()) {
                if change.start > line {
                    break;
                }
                line = change.end;
            }
            line == lines[side].end
        };
        let bar = !covered(0) || !covered(1);
        let check_box = changes.first().map_or(lines[1].start, |first| first.lines[1].start);
        Self { lines, changes, taken: Taken::All, check_box, bar }
    }

    /// What it shows as: its changes, or, with some of its lines left out, all of it as one (`handleValidData`).
    pub fn shown(&self, documents: [&jolt_editor::Document; 2]) -> Vec<Change> {
        if matches!(self.taken, Taken::Lines(_)) {
            let offsets = [0, 1].map(|side| lines_area(documents[side], self.lines[side].start, self.lines[side].end));
            return vec![Change { lines: self.lines.clone(), offsets, inner: None, taken: self.taken.clone() }];
        }
        self.changes.iter().map(|change| Change { taken: self.taken.clone(), ..change.clone() }).collect()
    }
}

/// Where it is kept what the commit takes of the file.
pub(super) struct Tracked {
    changes: Entity<PartialChanges>,
    path: MachinePathBuf,
    _watch: Subscription,
}

/// What is selected of the ranges of a file that a commit takes in or leaves out as one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SelectedTracked {
    /// Whether not all lines of some of them are.
    pub is_partial: bool,
    /// How many ranges are to be split into lines.
    pub splits: usize,
    pub lines: usize,
    pub has_included: bool,
    pub has_excluded: bool,
}

/// The state of ranges, by what is selected of them (`PartiallyExcludeSelectedLinesFromCommitAction.update`).
fn selected_of(ranges: &[ToggleableRange], side: usize, selected: &[Range<usize>]) -> Option<SelectedTracked> {
    let ranges: Vec<_> = ranges.iter().filter(|range| touches(&range.lines[side], selected)).collect();
    if ranges.is_empty() {
        return None;
    }
    let is_covered = |line: usize| selected.iter().any(|own| own.contains(&line));
    let is_split = |range: &ToggleableRange| matches!(range.taken, Taken::Lines(_));
    let is_partial = ranges.iter().any(|range| is_split(range) || !range.lines[side].clone().all(is_covered));
    let mut state = SelectedTracked {
        is_partial,
        splits: if ranges.iter().all(|range| is_split(range)) { 0 } else { ranges.len() },
        lines: selected.iter().map(ExactSizeIterator::len).sum(),
        has_included: false,
        has_excluded: false,
    };
    for range in ranges {
        match &range.taken {
            // `checkPartialSelectionState`: only of the lines selected.
            Taken::Lines(lines) => {
                let lines = range.lines[side].clone().zip(&lines[side]).filter(|(line, _)| is_covered(*line));
                for (_, is_included) in lines {
                    state.has_included |= is_included;
                    state.has_excluded |= !is_included;
                }
            }
            taken => {
                state.has_included |= taken.has_included();
                state.has_excluded |= taken.has_excluded();
            }
        }
    }
    Some(state)
}

impl SimpleDiffViewer {
    /// The commit takes the changes of the file at `path` as `changes` says.
    pub(crate) fn track(&mut self, changes: &Entity<PartialChanges>, path: &MachinePath, cx: &mut Context<Self>) {
        if self.tracked.is_some() {
            return;
        }
        // `MyTrackerListener.onExcludedFromCommitChange`.
        let watch = cx.observe(changes, |this, _, cx| this.follow_inclusion(cx));
        self.tracked = Some(Tracked { changes: changes.clone(), path: path.to_path_buf(), _watch: watch });
        self.follow_inclusion(cx);
    }

    /// Shows which changes the commit takes now.
    pub(super) fn follow_inclusion(&mut self, cx: &mut Context<Self>) {
        if self.take_inclusion(cx) {
            self.show_changes(cx);
            cx.emit(());
        }
        // The box in the title.
        cx.notify();
    }

    /// Takes over which of the ranges the commit includes. Whether that is another than before.
    fn take_inclusion(&mut self, cx: &App) -> bool {
        let Some(is_included) = self.change_list.included() else { return false };
        let tracker = self.tracked.as_ref().and_then(|tracked| tracked.changes.read(cx).tracker(&tracked.path));
        let mut changed = false;
        match tracker {
            Some(tracker) => {
                let is_same = |(own, theirs): (&ToggleableRange, &crate::partial_changes::LocalRange)| {
                    own.lines == [0, 1].map(|side| lines_of(&theirs.range, side))
                };
                let theirs = tracker.ranges();
                // Otherwise one of them hasn't seen the latest text yet, and what was known stays till then.
                if theirs.len() == self.toggleable.len() && self.toggleable.iter().zip(theirs).all(is_same) {
                    for (own, theirs) in self.toggleable.iter_mut().zip(theirs) {
                        changed |= own.taken != theirs.taken;
                        own.taken.clone_from(&theirs.taken);
                    }
                }
            }
            None => {
                let taken = if is_included { Taken::All } else { Taken::None };
                for own in &mut self.toggleable {
                    changed |= own.taken != taken;
                    own.taken = taken.clone();
                }
            }
        }
        if changed {
            self.collect_changes(cx);
        }
        changed
    }

    /// The ranges of a comparison made just now, with what was known of those that were there before.
    pub(super) fn set_ranges(&mut self, mut ranges: Vec<ToggleableRange>, cx: &App) {
        if let Some(is_included) = self.change_list.included() {
            for (index, range) in ranges.iter_mut().enumerate() {
                let is_same = |old: &&ToggleableRange| [0, 1].iter().all(|&side| old.lines[side].len() == range.lines[side].len());
                range.taken = match self.toggleable.get(index).filter(is_same) {
                    Some(old) => old.taken.clone(),
                    None if is_included => Taken::All,
                    None => Taken::None,
                };
            }
        }
        self.toggleable = ranges;
        self.take_inclusion(cx);
        self.collect_changes(cx);
    }

    fn collect_changes(&mut self, cx: &App) {
        let editors = self.editors.each_ref().map(|editor| editor.read(cx));
        let documents = editors.map(|editor| &**editor.document());
        self.changes = Rc::new(self.toggleable.iter().flat_map(|range| range.shown(documents)).collect());
    }

    /// How many changes there are, and how many of them the commit includes (`getStatusTextMessage`).
    pub fn count(&self) -> Option<(usize, usize)> {
        let counts = self.changes()?.iter().map(|change| change.taken.count());
        Some(counts.fold((0, 0), |sum, count| (sum.0 + count.0, sum.1 + count.1)))
    }

    /// What is selected of the ranges that the commit includes or leaves out as one, if anything is.
    pub fn selected_tracked(&self, side: usize, cx: &App) -> Option<SelectedTracked> {
        selected_of(&self.toggleable, side, &self.editors[side].read(cx).selected_lines())
    }

    /// Has the commit include the selected lines of a side, or leave them out
    /// (`PartiallyExcludeSelectedLinesFromCommitAction.actionPerformed`).
    pub fn include_selected(&mut self, side: usize, is_included: bool, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_tracked(side, cx) else { return };
        let lines = self.editors[side].read(cx).selected_lines();
        self.include(side, &lines, selected.is_partial, is_included, cx);
    }

    /// Has the commit include the selected changes, or leave them out when it includes all of them
    /// (`ExcludeSelectedChangesFromCommitAction`).
    pub fn toggle_selected(&mut self, side: usize, cx: &mut Context<Self>) {
        let selected = self.selected_changes(side, cx);
        let changes: Vec<&Change> = selected.iter().filter_map(|index| self.changes.get(*index)).collect();
        let includes = changes.iter().any(|change| change.taken.has_excluded());
        let lines = changes.iter().map(|change| &change.lines[1]).map(|lines| lines.start..lines.end.max(lines.start + 1));
        let lines: Vec<_> = lines.collect();
        self.include(1, &lines, false, includes, cx);
    }

    fn include(&mut self, side: usize, lines: &[Range<usize>], by_lines: bool, is_included: bool, cx: &mut Context<Self>) {
        let Some(Tracked { changes, path, .. }) = &self.tracked else { return };
        changes.update(cx, |changes, cx| match by_lines {
            true => changes.include_lines(path, side, lines, is_included, cx),
            false => changes.include_changes(path, side, lines, is_included, cx),
        });
    }

    /// `ExcludeAllCheckboxPanel.toggleState`.
    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let Some(Tracked { changes, path, .. }) = &self.tracked else { return };
        changes.update(cx, |changes, cx| {
            if let Some(inclusion) = changes.tracker(path).map(|tracker| tracker.inclusion()) {
                changes.include_all(path, inclusion != FileInclusion::All, cx);
            }
        });
    }

    /// The box for the whole file, in the title (`ExcludeAllCheckboxPanel`), `x` from the left in `width`, `y` from the top.
    pub(super) fn check_box_for_all(&self, [x, y, width]: [f32; 3], cx: &Context<Self>) -> Option<AnyElement> {
        let is_included = self.change_list.included()?;
        let tracker = self.tracked.as_ref().and_then(|tracked| tracked.changes.read(cx).tracker(&tracked.path));
        let icon = match tracker.map(|tracker| tracker.inclusion()) {
            Some(FileInclusion::NoChanges) => return None,
            Some(FileInclusion::Partly) => CHECK_BOX_INDETERMINATE,
            Some(FileInclusion::All) => CHECK_BOX_SELECTED,
            None if is_included => CHECK_BOX_SELECTED,
            Some(FileInclusion::None) | None => CHECK_BOX,
        };
        let check_box = div()
            .id("include-all")
            .absolute()
            .left(px(x))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                if event.standard_click() {
                    this.toggle_all(cx);
                }
            }))
            .child(jolt_ui::icon(icon).size(px(GUTTER_ICON_SIZE)));
        let place = div().relative().flex_none().self_start().mt(px(y)).w(px(width)).h(px(GUTTER_ICON_SIZE));
        Some(place.child(check_box).into_any_element())
    }

    /// The boxes and bars of a side's gutter (`createGutterToggleRenderers`).
    pub(super) fn inclusion_highlighters(&self, side: usize, cx: &Context<Self>) -> Vec<RangeHighlighter> {
        let mut highlighters = Vec::new();
        if self.change_list.included().is_none() {
            return highlighters;
        }
        let weak = cx.entity().downgrade();
        for range in &self.toggleable {
            let lines = range.lines[side].clone();
            if let Taken::Lines(taken) = &range.taken {
                let boxes = lines.zip(&taken[side]);
                highlighters.extend(boxes.map(|(line, is_included)| check_box(&weak, (side, line), true, *is_included, cx)));
                continue;
            }
            let is_included = range.taken == Taken::All;
            if side == 1 {
                highlighters.push(check_box(&weak, (side, range.check_box), false, is_included, cx));
            }
            if range.bar {
                let mut bar = RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.end }, LINE_MARKER_LAYER);
                // `EditorColors.DIFF_BLOCK_AREA_HIGHLIGHT_MARKER`, which falls back to `DELETED_LINES_COLOR`.
                let color = cx.theme().scheme_color("DIFF_BLOCK_AREA_HIGHLIGHT_MARKER");
                let tooltip = text("action.presentation.diff.include.into.commit.area.marker.text", cx).replace("<br>", "\n");
                bar.area_bar = color.or_else(|| cx.theme().scheme_color("DELETED_LINES_COLOR")).map(|color| AreaBar {
                    color,
                    tooltip: GutterTooltip { text: tooltip.into(), ..Default::default() },
                    // IntelliJ looks for the change at the left side's line on the right side.
                    on_click: including(&weak, (1, range.lines[1].start), false, !is_included),
                });
                highlighters.push(bar);
            }
        }
        highlighters
    }

    /// The box of the line under the mouse. It comes last: icons of a line are in the order of their highlighters, and an arrow
    /// keeps its place beside the number.
    pub(super) fn hovered_box(&self, side: usize, cx: &Context<Self>) -> Option<RangeHighlighter> {
        let (_, line) = self.hovered_line.filter(|(at, _)| *at == side)?;
        let is_included = self.box_under(side, line)?;
        Some(check_box(&cx.entity().downgrade(), (side, line), true, is_included, cx))
    }

    /// Whether a line would get a box of its own under the mouse, and which (`updateHoverHighlighter`): in a change that isn't
    /// split into lines, where there is no other box.
    fn box_under(&self, side: usize, line: usize) -> Option<bool> {
        let has_box = |range: &ToggleableRange| !matches!(range.taken, Taken::Lines(_)) && range.check_box == line;
        if side == 1 && self.toggleable.iter().any(has_box) {
            return None;
        }
        match self.changes.iter().find(|change| change.lines[side].contains(&line))?.taken {
            Taken::Lines(_) => None,
            Taken::All => Some(true),
            Taken::None => Some(false),
        }
    }

    /// `MyGutterMouseListener`: the mouse is over a side, or none.
    pub(super) fn mouse_over(&mut self, over: Option<(usize, Point<Pixels>)>, cx: &mut Context<Self>) {
        if !matches!(self.change_list, ChangeList::Commit(_)) {
            return;
        }
        let line = over.and_then(|(side, at)| Some((side, self.editors[side].read(cx).line_over_icons(at, cx)?)));
        let line = line.filter(|(side, line)| self.box_under(*side, *line).is_some());
        let before = std::mem::replace(&mut self.hovered_line, line);
        if before != line {
            for side in 0..2 {
                if [before, line].iter().flatten().any(|(of, _)| *of == side) {
                    self.install_side(side, cx);
                }
            }
        }
    }

    /// The parts of a change that show by lines, on one side: their lines, their kind's and whether the commit takes them.
    pub(super) fn split_lines(change: &Change, side: usize) -> Option<Vec<(Range<usize>, bool)>> {
        let Taken::Lines(taken) = &change.taken else { return None };
        let start = change.lines[side].start;
        if taken[side].is_empty() {
            return Some(vec![(start..start, true)]);
        }
        Some(runs(&taken[side]).map(|(lines, is_included)| (start + lines.start..start + lines.end, is_included)).collect())
    }
}

/// What a click on a box or a bar does (`toggleBlockExclusion`, `toggleLinePartialExclusion`).
fn including(viewer: &WeakEntity<SimpleDiffViewer>, (side, line): (usize, usize), by_line: bool, is_included: bool) -> ClickAction {
    let viewer = viewer.clone();
    Rc::new(move |_, cx| {
        // The editor is in use while it is clicked.
        let viewer = viewer.clone();
        cx.defer(move |cx| {
            viewer
                .update(cx, |viewer, cx| {
                    viewer.hovered_line = None;
                    viewer.include(side, &[line..line + 1], by_line, is_included, cx);
                })
                .ok();
        });
    })
}

type ClickAction = jolt_editor::markup::GutterIconAction;

/// `createCheckboxToggle`.
fn check_box(
    viewer: &WeakEntity<SimpleDiffViewer>,
    (side, line): (usize, usize),
    by_line: bool,
    is_included: bool,
    cx: &App,
) -> RangeHighlighter {
    let place = TargetArea::Lines { start_line: line, end_line: line };
    let mut check_box = RangeHighlighter::new(place, ADDITIONAL_SYNTAX_LAYER);
    let mut tooltip = text("action.presentation.diff.include.into.commit.text", cx).to_string();
    if let Some(shortcut) = ActionShortcuts::text(INCLUDE_WHOLE, cx) {
        tooltip += &format!(" ({shortcut})");
    }
    check_box.gutter_icon = Some(GutterIcon {
        path: if is_included { CHECK_BOX_SELECTED } else { CHECK_BOX }.into(),
        size: GUTTER_ICON_SIZE,
        tooltip: Some(GutterTooltip { text: tooltip.into(), ..Default::default() }),
        on_click: including(viewer, (side, line), by_line, !is_included),
        unported: false,
    });
    check_box
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(left: Range<usize>, right: Range<usize>, taken: Taken) -> ToggleableRange {
        let range = jolt_diff::Range { start1: left.start, end1: left.end, start2: right.start, end2: right.end };
        ToggleableRange { taken, ..ToggleableRange::new(range, Vec::new()) }
    }

    #[test]
    fn tells_what_is_selected() {
        let split = Taken::Lines([vec![false], vec![true, false]]);
        let ranges = [range(1..2, 1..3, Taken::All), range(5..6, 6..6, Taken::None), range(8..9, 8..10, split)];
        let state = |side, lines: Range<usize>| {
            selected_of(&ranges, side, &[lines]).map(|of| (of.is_partial, of.splits, of.lines, of.has_included, of.has_excluded))
        };
        assert_eq!(state(1, 4..5), None);
        assert_eq!(state(1, 1..3), Some((false, 1, 2, true, false)));
        assert_eq!(state(1, 1..2), Some((true, 1, 1, true, false)));
        // A change without lines there, by the one after it.
        assert_eq!(state(1, 6..7), Some((false, 1, 1, false, true)));
        // One that is split already, by the lines selected.
        assert_eq!(state(1, 8..9), Some((true, 0, 1, true, false)));
        assert_eq!(state(1, 9..10), Some((true, 0, 1, false, true)));
        assert_eq!(state(1, 1..10), Some((true, 3, 9, true, true)));
    }

    #[test]
    fn a_split_change_shows_as_one() {
        let document = |text| jolt_editor::Document::from_text(text);
        let (left, right) = (document("a\nb\nc\n"), document("a\nx\ny\nc\n"));
        let split = range(1..2, 1..3, Taken::Lines([vec![true], vec![true, false]]));
        let shown = split.shown([&left, &right]);
        assert_eq!((&shown[0].lines, &shown[0].offsets, shown.len()), (&[1..2, 1..3], &[2..4, 2..6], 1));
        assert_eq!(SimpleDiffViewer::split_lines(&shown[0], 1), Some(vec![(1..2, true), (2..3, false)]));
        let gone = range(1..2, 1..1, Taken::Lines([vec![false], vec![]])).shown([&left, &right]);
        assert_eq!(SimpleDiffViewer::split_lines(&gone[0], 1), Some(vec![(1..1, true)]));
        assert!(range(1..2, 1..3, Taken::All).shown([&left, &right]).is_empty());
    }
}
