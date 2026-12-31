// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffChangeUi.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleOnesideDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/OnesideTextDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/TwosideTextDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/DiffContentPanel.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/DiffSplitter.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/SyncScrollSupport.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/BaseSyncScrollable.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/DiffNotifications.kt
// - platform/diff-impl/src/com/intellij/diff/tools/util/KeyboardModifierListener.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/PrevNextDifferenceIterableBase.java
// - platform/diff-impl/src/com/intellij/diff/actions/ProxyUndoRedoAction.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/DiffPanelBase.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/DiffViewerBase.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/InitialScrollPositionSupport.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffViewerUtil.java
// - platform/diff-impl/src/com/intellij/diff/actions/impl/SetEditorSettingsActionGroup.kt
// - platform/diff-impl/src/com/intellij/diff/util/DiffDividerDrawUtil.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffDrawUtil.java
// - platform/diff-impl/src/com/intellij/diff/util/TextDiffTypeFactory.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (createTitle, getLineDiffType)
// - platform/diff-impl/src/com/intellij/diff/impl/ui/FilePathDiffTitleCustomizer.kt
// - platform/ide-core-impl/src/com/intellij/openapi/progress/util/BackgroundTaskUtil.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/SimpleLocalChangeListDiffViewer.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/LocalTrackerDiffUtil.kt (handleValidData)

//! The side-by-side comparison of two texts (`SimpleDiffViewer`): an editor for each side, the
//! left one mirrored, with each change's lines highlighted and joined across the divider
//! between them, the two kept scrolled to the same place, and each side's title above it. A file that
//! was added or deleted has one side, which shows alone (`SimpleOnesideDiffViewer`).

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, Focusable as _, Hsla, Pixels, Point, SharedString, Subscription, Task,
    WeakEntity, Window, canvas, div, point, prelude::*, px,
};
use jolt_diff::{ComparisonPolicy, InnerFragmentsPolicy, Utf16Text};
use jolt_editor::markup::{
    ADDITIONAL_SYNTAX_LAYER, DiffGutterMarker, GutterIcon, LineSeparator, PaintMode, RangeHighlighter, SeparatorPlacement, TargetArea,
};
use jolt_editor::{Document, EditMenuState, Editor, EditorEvent, EditorKind, Inspected, LineNumbers, Position, RangeMarker};
use jolt_settings::{DiffPlace, HighlightPolicy, IgnorePolicy, TextDiffSettings, TextDiffSettingsHolder};
use jolt_ui::copyable_label::CopyableLabel;
use jolt_ui::editor_hint::{EditorHint, GutterTooltip};
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::selectable_text::{Selectable, SelectableKind};
use jolt_ui::spinning_icon::BusyIcon;
use jolt_ui::wrapped_text::{Run, WrappedText};
use jolt_ui::{ActiveTheme as _, Theme};

use crate::annotate::menu::LineContext;
use crate::partial_changes::{Taken, touches};

mod aligning;
mod breadcrumbs;
mod content_formats;
mod folding;
mod inclusion;

pub use folding::FoldStates;
use inclusion::ToggleableRange;
pub use inclusion::{INCLUDE, INCLUDE_WHOLE};

/// `HighlighterLayer.SELECTION` and `HighlighterLayer.ERROR`.
const SELECTION_LAYER: i32 = 6000;
const ERROR_LAYER: i32 = 5000;
/// `DiffDrawUtil`'s layers.
const DEFAULT_LAYER: i32 = SELECTION_LAYER - 102;
const INLINE_LAYER: i32 = SELECTION_LAYER - 101;
const LINE_MARKER_LAYER: i32 = SELECTION_LAYER - 100;
/// `LAYER_PRIORITY_STEP` times `LAYER_PRIORITY_MAX`: above the marks of a comparison.
pub const TOP_PRIORITY: i32 = 5 * 3;
const STRIPE_LAYER: i32 = ERROR_LAYER - 1;
/// `TextDiffTypeFactory.MIDDLE_COLOR_FACTOR`.
const MIDDLE_COLOR_FACTOR: f64 = 0.6;
/// `DiffDrawUtil.CTRL_PROXIMITY_X`.
const CTRL_PROXIMITY_X: f32 = 0.3;
/// `AllIcons.Diff.ArrowRight` and `Arrow` (`DiffUtil.getArrowIcon`), and the gutter check boxes.
const ARROW_RIGHT: &str = "expui/diff/arrowRight@14x14.svg";
const ARROW_LEFT: &str = "expui/diff/arrow@14x14.svg";
/// `AllIcons.Diff.ArrowRightDown` and `ArrowLeftDown` (`DiffUtil.getArrowDownIcon`).
const ARROW_RIGHT_DOWN: &str = "expui/diff/arrowRightDown@14x14.svg";
const ARROW_LEFT_DOWN: &str = "expui/diff/arrowLeftDown@14x14.svg";
/// The gutter icons' size.
const GUTTER_ICON_SIZE: f32 = 14.;
/// `AllIcons.Ide.Readonly`.
const READ_ONLY_ICON: &str = "expui/general/locked.svg";
const LOCK_SIZE: f32 = 16.;
/// `JBUI.Panels.simplePanel(4, 0)`: the gap after the commit check box in the title.
const CHECK_BOX_TITLE_GAP: f32 = 4.;
/// `FilePathDiffTitleCustomizer`: the revision label's `ipadx`.
const REVISION_LABEL_IPAD: f32 = 8.;

/// A change's kind (`TextDiffType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffType {
    Inserted,
    Deleted,
    Modified,
}

/// A kind's colors (`TextDiffTypeImpl`).
#[derive(Debug, Clone, Copy)]
struct TypeColors {
    color: Hsla,
    ignored: Hsla,
    marker: Option<Hsla>,
}

impl DiffType {
    /// `DiffUtil.getDiffType`: by which side is empty.
    pub fn of(empty1: bool, empty2: bool) -> Self {
        match (empty1, empty2) {
            (true, false) => Self::Inserted,
            (false, true) => Self::Deleted,
            _ => Self::Modified,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Inserted => "DIFF_INSERTED",
            Self::Deleted => "DIFF_DELETED",
            Self::Modified => "DIFF_MODIFIED",
        }
    }

    /// `getColor` (the attributes' background, else `JBColor.DARK_GRAY`), `getIgnoredColor` (the
    /// foreground, else the color mixed with the editor's background) and `getMarkerColor`.
    fn colors(self, theme: &Theme) -> TypeColors {
        let attributes = theme.scheme_attributes(self.key());
        let color = attributes.and_then(|a| a.background).map(jolt_ui::hsla).unwrap_or_else(|| gpui::rgb(0x404040).into());
        let background = jolt_ui::current_theme::editor::background(theme);
        let ignored = attributes
            .and_then(|a| a.foreground)
            .map(jolt_ui::hsla)
            .unwrap_or_else(|| jolt_ui::color_util::mix(color, background, MIDDLE_COLOR_FACTOR));
        TypeColors { color, ignored, marker: attributes.and_then(|a| a.error_stripe).map(jolt_ui::hsla) }
    }
}

impl DiffType {
    /// A changed word (`InlineHighlighterBuilder`).
    pub fn inline(self, range: Range<usize>, theme: &Theme) -> RangeHighlighter {
        let mut word = RangeHighlighter::new(TargetArea::Exact { start: range.start, end: range.end }, INLINE_LAYER);
        word.background = Some(self.colors(theme).color);
        word
    }

    /// Lines whose changed words are marked by themselves (`LineHighlighterBuilder.withIgnored`), without marks beside them.
    pub fn ignored_lines(self, lines: Range<usize>, theme: &Theme) -> RangeHighlighter {
        let mut line = RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.end }, DEFAULT_LAYER);
        line.background = Some(self.colors(theme).ignored);
        line
    }

    /// Changed lines, marked in the gutter as well (`LineHighlighterBuilder`): the whole of them, or only `ignored` with the
    /// changed words marked by themselves.
    pub fn lines(self, lines: Range<usize>, ignored: bool, theme: &Theme) -> RangeHighlighter {
        let colors = self.colors(theme);
        let mut line = RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.end }, DEFAULT_LAYER);
        line.background = (!lines.is_empty()).then_some(if ignored { colors.ignored } else { colors.color });
        line.gutter = Some(DiffGutterMarker {
            start_line: lines.start,
            end_line: lines.end,
            color: colors.color,
            ignored_color: colors.ignored,
            editor_mode: if ignored { PaintMode::IGNORED } else { PaintMode::DEFAULT },
            gutter_mode: PaintMode::DEFAULT,
            aligned_sides: false,
        });
        line
    }
}

/// Whether the Control key is down, wherever the focus is (`KeyboardModifierListener`).
struct ControlKey(bool);

impl gpui::Global for ControlKey {}

impl ControlKey {
    fn is_down(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|key| key.0)
    }

    fn set(is_down: bool, cx: &mut App) {
        if Self::is_down(cx) != is_down {
            cx.set_global(Self(is_down));
        }
    }
}

/// Has the comparisons follow the Control key: for the root of each window that can have one.
pub fn follow_control_key(event: &gpui::ModifiersChangedEvent, _: &mut Window, cx: &mut App) {
    ControlKey::set(event.modifiers.control, cx);
}

/// How changes are copied to the other side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Copying {
    /// The side they are copied from.
    pub from: usize,
    /// Whether they go after the other side's lines, and not in their place.
    pub appends: bool,
}

impl Copying {
    /// The actions that copy the changes selected on the current side.
    const ACTIONS: [(&str, Self); 4] = [
        ("Diff.ApplyLeftSide", Self { from: 0, appends: false }),
        ("Diff.AppendLeftSide", Self { from: 0, appends: true }),
        ("Diff.ApplyRightSide", Self { from: 1, appends: false }),
        ("Diff.AppendRightSide", Self { from: 1, appends: true }),
    ];

    pub fn of_action(id: &str) -> Option<Self> {
        Self::ACTIONS.iter().find(|(action, _)| *action == id).map(|(_, copying)| *copying)
    }

    /// `DiffUtil.getArrowIcon` or `getArrowDownIcon`.
    fn icon(self) -> &'static str {
        match (self.from, self.appends) {
            (0, false) => ARROW_RIGHT,
            (0, true) => ARROW_RIGHT_DOWN,
            (_, false) => ARROW_LEFT,
            (_, true) => ARROW_LEFT_DOWN,
        }
    }
}

/// Whether a comparison is of a file in a change list (`LocalChangeListDiffRequest`, shown by `SimpleLocalChangeListDiffViewer`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ChangeList {
    #[default]
    None,
    Plain,
    /// Where changes can be left out of the commit (`LocalChangeListDiffTool.ALLOW_EXCLUDE_FROM_COMMIT`): whether it includes the
    /// file.
    Commit(bool),
}

impl ChangeList {
    pub fn included(self) -> Option<bool> {
        match self {
            Self::Commit(included) => Some(included),
            Self::None | Self::Plain => None,
        }
    }
}

/// Where a comparison starts, rather than at its first change (`InitialScrollPositionSupport`).
#[derive(Clone, PartialEq, Debug)]
pub enum Start {
    /// `ScrollToPolicy.FIRST_CHANGE` and `LAST_CHANGE`.
    FirstChange,
    LastChange,
    /// A line of a side, in the middle of the view (`DiffUserDataKeys.SCROLL_TO_LINE`).
    Line(usize, usize),
    /// The line that a commit's line is now, among the changed ones if it can be (`DiffUserDataKeysEx.NAVIGATION_CONTEXT`).
    Context(Arc<LineContext>),
    /// Where it was left.
    Positions(VisiblePositions),
}

/// Each side's caret and scroll position (`EditorsVisiblePositions`).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct VisiblePositions {
    carets: [Position; 2],
    points: [Point<Pixels>; 2],
}

/// A changed block of lines (`SimpleDiffChange` over its `LineFragment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Each side's changed lines.
    pub lines: [Range<usize>; 2],
    /// Each side's changed characters.
    pub offsets: [Range<usize>; 2],
    /// The changed words within, as each side's characters (`getInnerFragments`).
    pub inner: Option<Vec<[Range<usize>; 2]>>,
    /// What a commit takes of it.
    pub taken: Taken,
}

impl Change {
    /// `DiffUtil.getLineDiffType`.
    pub fn diff_type(&self) -> DiffType {
        DiffType::of(self.lines[0].is_empty(), self.lines[1].is_empty())
    }
}

/// What counts as a difference and what is marked in it (`TwosideTextDiffProvider`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Policies {
    ignore: IgnorePolicy,
    highlight: HighlightPolicy,
}

impl Policies {
    /// `IgnorePolicy.getComparisonPolicy`.
    fn comparison(self) -> ComparisonPolicy {
        match self.ignore {
            IgnorePolicy::Default | IgnorePolicy::Formatting => ComparisonPolicy::Default,
            IgnorePolicy::TrimWhitespaces => ComparisonPolicy::TrimWhitespaces,
            IgnorePolicy::IgnoreWhitespaces | IgnorePolicy::IgnoreWhitespacesChunks => ComparisonPolicy::IgnoreWhitespaces,
        }
    }

    /// `HighlightPolicy.getFragmentsPolicy`.
    fn fragments(self) -> InnerFragmentsPolicy {
        match self.highlight {
            HighlightPolicy::ByWord | HighlightPolicy::ByWordSplit => InnerFragmentsPolicy::Words,
            HighlightPolicy::ByChar => InnerFragmentsPolicy::Chars,
            HighlightPolicy::ByLine | HighlightPolicy::DoNotHighlight => InnerFragmentsPolicy::None,
        }
    }

    /// `HighlightPolicy.isShouldSquash`: whether adjoining blocks are one.
    fn squashes(self) -> bool {
        self.highlight != HighlightPolicy::ByWordSplit
    }

    /// `IgnorePolicy.isShouldTrimChunks`.
    fn trims(self) -> bool {
        self.ignore == IgnorePolicy::IgnoreWhitespacesChunks
    }

    /// `HighlightPolicy.isShouldCompare`.
    fn compares(self) -> bool {
        self.highlight != HighlightPolicy::DoNotHighlight
    }
}

/// `SimpleDiffViewer.computeDifferences`: the changed lines. None when the texts are too big to compare
/// (`DiffTooBigException`).
fn compare(left: &str, right: &str, policies: Policies) -> Option<Vec<Change>> {
    if !policies.compares() {
        return Some(Vec::new());
    }
    let texts = [Utf16Text::new(left), Utf16Text::new(right)];
    let [text1, text2] = [&texts[0].units, &texts[1].units];
    let fragments = jolt_diff::compare_lines_inner(text1, text2, policies.comparison(), policies.fragments()).ok()?;
    Some(changes_of(&fragments, &texts, policies))
}

/// `TwosideTextDiffProviderBase.compare`: the blocks squashed and trimmed as the policies say.
fn changes_of(fragments: &[jolt_diff::LineFragment], texts: &[Utf16Text; 2], policies: Policies) -> Vec<Change> {
    let [text1, text2] = [&texts[0].units, &texts[1].units];
    let fragments = jolt_diff::process_blocks(fragments, text1, text2, policies.comparison(), policies.squashes(), policies.trims());
    let chars = |side: usize, start: usize, end: usize| texts[side].char_offset(start)..texts[side].char_offset(end);
    fragments
        .into_iter()
        .map(|f| Change {
            lines: [f.start_line1..f.end_line1, f.start_line2..f.end_line2],
            offsets: [chars(0, f.start_offset1, f.end_offset1), chars(1, f.start_offset2, f.end_offset2)],
            // Inner fragments are relative to the block's start.
            inner: f.inner_fragments.map(|inner| {
                inner
                    .into_iter()
                    .map(|i| {
                        [
                            chars(0, f.start_offset1 + i.start_offset1, f.start_offset1 + i.end_offset1),
                            chars(1, f.start_offset2 + i.start_offset2, f.start_offset2 + i.end_offset2),
                        ]
                    })
                    .collect()
            }),
            taken: Taken::All,
        })
        .collect()
}

/// What comparing found.
#[derive(Default)]
struct Compared {
    changes: Vec<Change>,
    /// The line status tracker's ranges with them, for a file of a change list.
    toggleable: Vec<ToggleableRange>,
    /// `isContentsEqual`: whether the texts are the same, whatever is left out of the changes.
    equal: bool,
}

/// `LocalTrackerDiffUtil.handleValidData`: the changes within each of the line status tracker's ranges.
fn compare_tracked(left: &str, right: &str, policies: Policies) -> Option<Compared> {
    let texts = [Utf16Text::new(left), Utf16Text::new(right)];
    let [text1, text2] = [&texts[0].units, &texts[1].units];
    let ranges = jolt_diff::line_status_ranges(text2, text1);
    let equal = ranges.is_empty();
    if !policies.compares() {
        return Some(Compared { equal, ..Default::default() });
    }
    let fragments = jolt_diff::compare_ranges_inner(&ranges, text1, text2, policies.comparison(), policies.fragments()).ok()?;
    let mut changes = Vec::new();
    let mut toggleable = Vec::with_capacity(ranges.len());
    for (range, fragments) in ranges.iter().zip(&fragments) {
        let within = changes_of(fragments, &texts, policies);
        changes.extend(within.iter().cloned());
        toggleable.push(ToggleableRange::new(*range, within));
    }
    Some(Compared { changes, toggleable, equal })
}

/// A side's title (`DiffUtil.createTitle`, with `FilePathDiffTitleCustomizer` for a revision of a
/// file): the revision, and the file's path when the title shows it.
#[derive(Debug, Clone, Default)]
pub struct DiffTitle {
    pub revision: String,
    pub path: Option<String>,
    /// The path as its tooltip has it, from the user's home on.
    pub full_path: Option<String>,
    pub label: RevisionLabel,
    /// What the side's file is written in (`DocumentContent.getCharset`, `hasBom`, `getLineSeparator`): none for other texts.
    pub format: Option<jolt_editor::document::FileFormat>,
}

/// What a title has its text in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RevisionLabel {
    /// A copyable label (`DiffUtil.createTitle`).
    #[default]
    Copyable,
    /// A plain one (`DiffEditorTitleDetails.RevisionLabelProvider`).
    Plain,
    /// A text pane, whose tooltip tells the commit (`ContentRevisionLabel`).
    Pane,
}

/// What a side shows: an editor's document, which it changes too, or a text of its own.
#[derive(Clone)]
pub struct DiffSide {
    pub text: String,
    /// The editor whose document the side shows (a file's document content).
    pub source: Option<Entity<Editor>>,
    /// The characters of `source`'s document that are the side's text, rather than all of it (`DocumentFragmentContent`).
    pub part: Option<Range<usize>>,
    /// The index the text's first line has in the whole text that it is a part of.
    pub first_line: usize,
    /// Whether there is no such side (`EmptyContent`).
    pub missing: bool,
    /// Whether the user can change the side's text: one following an editor always can.
    pub editable: bool,
    pub inspected: Inspected,
    pub title: DiffTitle,
}

impl DiffSide {
    /// A text of its own.
    pub fn text(text: String, editable: bool, title: DiffTitle) -> Self {
        Self { text, source: None, part: None, first_line: 0, missing: false, editable, inspected: Inspected::Partly, title }
    }

    /// The side that an added or deleted file hasn't: the other one shows alone (`SimpleOnesideDiffViewer`).
    pub fn missing(title: DiffTitle) -> Self {
        Self { missing: true, ..Self::text(String::new(), false, title) }
    }

    /// The document that `editor` shows.
    pub fn document(editor: &Entity<Editor>, title: DiffTitle) -> Self {
        Self { source: Some(editor.clone()), inspected: Inspected::Fully, ..Self::text(String::new(), true, title) }
    }

    /// The characters `part` of the document that `editor` shows (`DiffContentFactory.createFragment`).
    pub fn part_of(editor: &Entity<Editor>, part: Range<usize>, title: DiffTitle) -> Self {
        Self { part: Some(part), inspected: Inspected::Not, ..Self::document(editor, title) }
    }

    /// Lines of a text that can't be changed.
    pub fn lines(text: &str, lines: Range<usize>, title: DiffTitle) -> Self {
        let document = Document::from_text(text);
        let part = lines_range(&document, lines.clone());
        let text = document.text(part.start, part.end);
        Self { first_line: lines.start, inspected: Inspected::Not, ..Self::text(text, false, title) }
    }
}

/// The anchor of a scroll to a change (`SyncScrollSupport.Anchor`): while the master moves from
/// its start to its end offset, the slave moves in step between its own.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    master_start: f32,
    master_end: f32,
    slave_start: f32,
    slave_end: f32,
}

/// What a banner over the sides says (`DiffNotifications`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DiffNotification {
    EqualContents,
    TooBig,
}

impl DiffNotification {
    /// Its status and its text's key in DiffBundle, with what the sides differ in though their texts are equal.
    fn look(self, differences: content_formats::Differences) -> (Status, &'static str) {
        match self {
            Self::EqualContents => (Status::Info, differences.message()),
            Self::TooBig => (Status::Warning, "error.can.not.calculate.diff.file.too.big"),
        }
    }
}

pub struct SimpleDiffViewer {
    editors: [Entity<Editor>; 2],
    /// The side that shows alone, as one change, when there is no other (`SimpleOnesideDiffViewer`).
    only: Option<usize>,
    breadcrumbs: [Option<Entity<jolt_editor::BreadcrumbsPanel>>; 2],
    /// The editors each side follows, whose document it shows and changes.
    sources: [Option<WeakEntity<Editor>>; 2],
    /// The parts of their documents that the sides show, rather than all.
    parts: [Option<Rc<RangeMarker>>; 2],
    titles: [DiffTitle; 2],
    /// Whether the titles show a lock: the sides that couldn't be changed at first (`DiffUtil.createTextTitles`).
    locked: [bool; 2],
    editable: [bool; 2],
    /// What taking the text of each side is called, where not Accept or Revert (`VCS_DIFF_ACCEPT_LEFT_ACTION_TEXT`).
    accept_texts: [Option<SharedString>; 2],
    /// What the titles' revisions tell of their commits.
    revision_tooltips: [Option<SharedString>; 2],
    change_list: ChangeList,
    /// Whose settings it has.
    place: DiffPlace,
    policies: Policies,
    changes: Rc<Vec<Change>>,
    /// Whether the texts were too big to compare.
    too_big: bool,
    /// Whether the texts compared are the same (`SimpleDiffModel.isContentsEqual`).
    equal: bool,
    /// Whether the changes are those of the sides' texts.
    ready: bool,
    rediff: Option<Task<()>>,
    /// Turns while a comparison takes long (`StatusPanel.setBusy`).
    busy: BusyIcon,
    window: AnyWindowHandle,
    /// The texts that the changes are of.
    compared: Option<[ropey::Rope; 2]>,
    /// What the lines beside each other were put there for, if they are.
    aligned: Option<aligning::Aligned>,
    /// The first comparison still has to scroll to its first change (`InitialScrollHelper`).
    initial_scroll: bool,
    /// The ranges the commit can include or leave out, for a file of a change list.
    toggleable: Vec<ToggleableRange>,
    tracked: Option<inclusion::Tracked>,
    /// The side and the line under the mouse that gets a box of its own (`GutterCheckboxMouseMotionListener`).
    hovered_line: Option<(usize, usize)>,
    /// Where it scrolls to instead.
    start: Option<Start>,
    /// The banner over the sides (`DiffPanelBase.addNotification`).
    notification: Option<DiffNotification>,
    /// The editors' scroll positions when last seen (`VisibleAreaEvent`'s old rectangle).
    scroll: [Point<Pixels>; 2],
    /// Inside a scroll the viewer makes (`SyncScrollSupportBase.isDuringSyncScroll`).
    syncing: bool,
    /// `isSoftWrapForced`.
    wraps_by_force: bool,
    anchor: Option<(usize, Anchor)>,
    /// The side of the editor last focused (`FocusTrackerSupport.Twoside`), the right at first.
    current: usize,
    folds: folding::UnchangedFolds,
    _subscriptions: Vec<Subscription>,
}

impl gpui::EventEmitter<()> for SimpleDiffViewer {}

/// Emitted to open a line of a side in its file (`OpenInEditorWithMouseAction`).
pub struct OpenLine {
    pub side: usize,
    pub line: usize,
}

impl gpui::EventEmitter<OpenLine> for SimpleDiffViewer {}

/// `ProgressUIUtil.DEFAULT_PROGRESS_DELAY_MILLIS`.
const SLOW: Duration = Duration::from_millis(300);

/// `BackgroundTaskUtil.executeAndTryWait`: what the task finds, and calls `slow` if that takes longer than `wait`.
async fn try_wait<T: 'static>(task: Task<T>, wait: Duration, slow: impl FnOnce(&mut gpui::AsyncApp), cx: &mut gpui::AsyncApp) -> T {
    let enough = cx.background_executor().timer(wait);
    match futures::future::select(task, enough).await {
        futures::future::Either::Left((found, _)) => found,
        futures::future::Either::Right((_, task)) => {
            slow(cx);
            task.await
        }
    }
}

impl SimpleDiffViewer {
    /// Shows both texts in the language of the file at `path`.
    pub fn set_language(&mut self, path: &jolt_util::machine_path::MachinePath, cx: &mut Context<Self>) {
        for editor in &self.editors {
            editor.update(cx, |editor, cx| editor.set_language(path, cx));
        }
    }

    pub fn new(sides: [DiffSide; 2], change_list: ChangeList, place: DiffPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = Vec::new();
        let [left, right] = sides;
        let titles = [left.title.clone(), right.title.clone()];
        let only = if left.missing { Some(1) } else { right.missing.then_some(0) };
        // Only the viewer of two sides is replaced by the change list's (`LocalChangeListDiffTool`).
        let change_list = if only.is_some() { ChangeList::None } else { change_list };
        let sources = [left.source.as_ref().map(Entity::downgrade), right.source.as_ref().map(Entity::downgrade)];
        let editable = [left.editable || left.source.is_some(), right.editable || right.source.is_some()];
        // `DiffContentFactoryEx`: a text is of its path's file type, or of the other side's (the
        // `referent`).
        let paths = [left.title.path.clone(), right.title.path.clone()];
        let path = |side: usize| paths[side].clone().or(paths[1 - side].clone());
        let parts = [&left, &right].map(|side| {
            let (source, part) = (side.source.as_ref()?, side.part.clone()?);
            Some(source.update(cx, |source, _| source.mark_range(part)))
        });
        let settings = TextDiffSettings::of(place, cx);
        let mut languages = [path(0), path(1)].into_iter();
        let mut others = [right.source.clone(), left.source.clone()].into_iter();
        let editors = [left, right].map(|side| {
            let language = languages.next().flatten();
            let other = others.next().flatten().or(side.source.clone());
            let editable = side.editable || side.source.is_some();
            cx.new(|cx| {
                let mut document = Document::from_text(&side.text);
                match (language, &other) {
                    (Some(path), _) => document.set_language(jolt_util::machine_path::MachinePath::new(&path)),
                    (None, Some(other)) => document.set_language_of(other.read(cx).document()),
                    (None, None) => {}
                }
                let mut editor = Editor::new(Arc::new(document), window, cx);
                match &side.source {
                    Some(source) if side.part.is_some() => editor.set_original(source, cx),
                    Some(source) => editor.sync_document(source, cx),
                    None => {}
                }
                editor.set_line_numbers(LineNumbers::From(side.first_line), cx);
                // `DiffUtil.createEditor`: a diff editor, a viewer when it can't be changed.
                editor.set_kind(EditorKind::Diff, cx);
                editor.set_viewer(!editable, cx);
                // A text of its own isn't a project file: less is analyzed.
                editor.set_inspected(side.inspected, cx);
                // `SetEditorSettingsActionGroup.applyDefaults`.
                editor.set_decorations(settings.decorations, cx);
                editor
            })
        });
        // One side with a very long line has both wrapped.
        let wraps_by_force = !settings.soft_wraps && editors.iter().any(|editor| editor.read(cx).has_forced_wraps());
        for editor in &editors {
            editor.update(cx, |editor, cx| editor.set_soft_wraps(settings.soft_wraps || wraps_by_force, cx));
        }
        // `TwosideTextDiffViewer`: the left editor's scroll bar on its left.
        if only.is_none() {
            editors[0].update(cx, |editor, cx| editor.set_vertical_scrollbar_left(true, cx));
        }
        for side in 0..2 {
            let editor = editors[side].clone();
            subscriptions.push(cx.subscribe(&editor, move |this, editor, event, cx| {
                match event {
                    EditorEvent::DocumentChanged(change) => this.side_changed(side, &editor, change.clone(), cx),
                    EditorEvent::OverUnchanged(over) => this.hover_unchanged(side, *over, cx),
                    EditorEvent::UnchangedClicked(id) => this.click_unchanged(*id, cx),
                    EditorEvent::LineNumberClicked(line) => cx.emit(OpenLine { side, line: *line }),
                    _ => {}
                }
                // The file's editor knows whom to ask.
                if let EditorEvent::UndoCommand { id, redo } = event
                    && let Some(source) = this.sources[side].as_ref().and_then(WeakEntity::upgrade)
                {
                    source.update(cx, |_, cx| cx.emit(EditorEvent::UndoCommand { id: *id, redo: *redo }));
                }
            }));
            subscriptions.push(cx.observe(&editor, move |this, _, cx| {
                this.follow_folds(side, cx);
                this.visible_area_changed(side, cx);
            }));
            let focus = editor.read(cx).focus_handle(cx);
            subscriptions.push(cx.on_focus(&focus, window, move |this, _, cx| {
                if this.current != side {
                    this.current = side;
                    cx.notify();
                }
            }));
            if let Some(source) = sources[side].as_ref().and_then(WeakEntity::upgrade) {
                if parts[side].is_none() {
                    editor.update(cx, |editor, cx| editor.follow_annotated_changes(&source, cx));
                    let editor = editor.clone();
                    subscriptions.push(cx.observe(&source, move |_, source, cx| {
                        editor.update(cx, |editor, cx| editor.follow_annotated_changes(&source, cx));
                    }));
                }
                subscriptions.push(cx.subscribe(&source, move |this, source, event, cx| {
                    if matches!(event, EditorEvent::DocumentChanged(_) | EditorEvent::DocumentFollowed) {
                        this.source_changed(side, &source, cx);
                    }
                    if matches!(event, EditorEvent::HistoryChanged) && this.parts[side].is_none() {
                        this.editors[side].update(cx, |editor, cx| editor.follow_history(&source, cx));
                    }
                }));
            }
        }
        subscriptions.push(cx.observe_global::<ControlKey>(|this: &mut Self, cx| {
            if this.ready && this.only.is_none() {
                this.install_highlighters(cx);
            }
        }));
        subscriptions.push(cx.observe_window_activation(window, |_, _, cx| ControlKey::set(false, cx)));
        // `TextDiffProviderBase.MyListener`: what is ignored is so in all comparisons.
        subscriptions.push(cx.observe_global::<TextDiffSettingsHolder>(|this: &mut Self, cx| {
            let ignore = this.settings(cx).ignore;
            // `SimpleAlignedDiffModel.alignModeChanged`.
            if this.policies.ignore != ignore || this.aligns(cx) != this.aligned.is_some() {
                this.policies.ignore = ignore;
                this.schedule_rediff(cx);
            }
        }));
        let mut this = Self {
            place,
            editors,
            only,
            breadcrumbs: Default::default(),
            sources,
            parts,
            titles,
            locked: editable.map(|editable| !editable),
            editable,
            accept_texts: [None, None],
            revision_tooltips: [None, None],
            change_list,
            policies: Policies { ignore: settings.ignore, highlight: settings.highlight },
            changes: Rc::default(),
            too_big: false,
            equal: false,
            ready: false,
            rediff: None,
            busy: BusyIcon::default(),
            window: window.window_handle(),
            compared: None,
            aligned: None,
            initial_scroll: true,
            start: None,
            toggleable: Vec::new(),
            tracked: None,
            hovered_line: None,
            notification: None,
            scroll: [Point::default(); 2],
            syncing: false,
            wraps_by_force,
            anchor: None,
            current: only.unwrap_or(1),
            folds: Default::default(),
            _subscriptions: subscriptions,
        };
        for side in 0..2 {
            this.show_part(side, cx);
        }
        this.schedule_rediff(cx);
        this
    }

    /// What turns beside the header's text while a comparison takes long.
    pub fn busy(&self) -> &BusyIcon {
        &self.busy
    }

    /// Whether the file has one side only.
    pub fn is_one_sided(&self) -> bool {
        self.only.is_some()
    }

    /// The side with the focus, if it shows the whole document of `source`.
    pub fn focused_side_of(&self, source: &Entity<Editor>, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        let shows =
            |side: &usize| self.parts[*side].is_none() && self.sources[*side].as_ref().is_some_and(|own| *own == source.downgrade());
        let is_focused = |editor: &&Entity<Editor>| editor.focus_handle(cx).contains_focused(window, cx);
        (0..2).filter(shows).map(|side| &self.editors[side]).find(is_focused).cloned()
    }

    /// The changes, once compared.
    pub fn changes(&self) -> Option<&[Change]> {
        self.ready.then_some(self.changes.as_slice())
    }

    /// A side's editor changed its document: the side's editor follows it into its source's,
    /// and the comparison is redone (`scheduleRediff`).
    fn side_changed(&mut self, side: usize, editor: &Entity<Editor>, change: jolt_editor::DocumentChange, cx: &mut Context<Self>) {
        let source = self.sources[side].as_ref().and_then(WeakEntity::upgrade);
        match (source, &self.parts[side]) {
            (Some(source), Some(part)) => {
                if let Some(range) = part.range()
                    && source.read(cx).document().text(range.start, range.end) != editor.read(cx).text()
                {
                    let typed = editor.read(cx).last_change_was_typed();
                    source.update(cx, |source, cx| source.take_change_of_part(range.start, &change, typed, cx));
                }
            }
            (Some(source), None) if !Arc::ptr_eq(source.read(cx).document(), editor.read(cx).document()) => {
                source.update(cx, |source, cx| source.adopt_document(editor, change, cx));
            }
            _ => {}
        }
        self.schedule_rediff(cx);
    }

    /// A side that shows a part of its source's document takes the text that is there now (`onDocumentChanged1`).
    fn show_part(&mut self, side: usize, cx: &mut Context<Self>) {
        let (Some(source), Some(part)) = (self.sources[side].as_ref().and_then(WeakEntity::upgrade), &self.parts[side]) else {
            return;
        };
        let (text, numbers) = match part.range() {
            Some(range) => {
                let document = source.read(cx).document();
                (document.text(range.start, range.end), LineNumbers::From(document.position_of(range.start).0))
            }
            None => {
                // DiffBundle `synchronize.document.and.its.fragment.range.error`.
                let text = ActionTexts::message("messages.DiffBundle", "synchronize.document.and.its.fragment.range.error", &[], cx);
                self.editable[side] = false;
                (text.unwrap_or_default().to_string(), LineNumbers::Hidden)
            }
        };
        let editable = self.editable[side];
        self.editors[side].update(cx, |editor, cx| {
            editor.show_text(&text, cx);
            editor.set_line_numbers(numbers, cx);
            editor.set_viewer(!editable, cx);
        });
    }

    /// The editor a side follows changed its document.
    fn source_changed(&mut self, side: usize, source: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = self.editors[side].clone();
        if self.parts[side].is_some() {
            // Once every change of this step is known.
            let this = cx.weak_entity();
            return cx.defer(move |cx| {
                this.update(cx, |this, cx| this.show_part(side, cx)).ok();
            });
        }
        if !Arc::ptr_eq(source.read(cx).document(), editor.read(cx).document()) {
            editor.update(cx, |editor, cx| editor.sync_document(source, cx));
            self.schedule_rediff(cx);
        }
    }

    /// `scheduleRediff`: compares the sides' texts away from the UI thread, then installs the
    /// changes' highlighters (`SimpleDiffViewer.apply`).
    fn schedule_rediff(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.only {
            // `SimpleOnesideDiffViewer.performRediff`: every line there is.
            let document = self.editors[side].read(cx).document();
            let (count, length) = (document.line_count().max(1), document.len_chars());
            let on_side = |end: usize| [0, 1].map(|other| if other == side { 0..end } else { 0..0 });
            let change = Change { lines: on_side(count), offsets: on_side(length), inner: None, taken: Taken::All };
            self.changes = Rc::new(self.policies.compares().then_some(change).into_iter().collect());
            self.ready = true;
            self.install_highlighters(cx);
            cx.emit(());
            return;
        }
        let texts = self.editors.each_ref().map(|editor| editor.read(cx).text());
        let tracked = self.change_list != ChangeList::None;
        let policies = self.policies;
        let ropes = self.editors.each_ref().map(|editor| editor.read(cx).document().rope().clone());
        let task = cx.background_spawn(async move {
            if tracked {
                return compare_tracked(&texts[0], &texts[1], policies);
            }
            let changes = compare(&texts[0], &texts[1], policies)?;
            Some(Compared { changes, toggleable: Vec::new(), equal: texts[0] == texts[1] })
        });
        // `rediff`: with the focus in its window, or at first, it only tells once that takes long.
        let patient = self.compared.is_none() || cx.active_window() == Some(self.window);
        let wait = if patient { SLOW } else { Duration::ZERO };
        self.rediff = Some(cx.spawn(async move |this, cx| {
            let slow = |cx: &mut gpui::AsyncApp| {
                this.update(cx, |this, cx| {
                    if this.busy.set(true, cx) {
                        cx.notify();
                    }
                })
                .ok();
            };
            let found = try_wait(task, wait, slow, cx).await;
            this.update(cx, |this, cx| {
                this.busy.set(false, cx);
                this.too_big = found.is_none();
                this.notification = match &found {
                    None => Some(DiffNotification::TooBig),
                    Some(found) => (found.changes.is_empty() && found.equal).then_some(DiffNotification::EqualContents),
                };
                let Compared { changes, toggleable, equal } = found.unwrap_or_default();
                this.equal = equal;
                this.hovered_line = None;
                if tracked {
                    this.set_ranges(toggleable, cx);
                } else {
                    this.changes = Rc::new(changes);
                }
                this.ready = true;
                this.compared = Some(ropes);
                this.show_changes(cx);
                this.try_initial_scroll(cx);
                cx.emit(());
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows the changes found.
    fn show_changes(&mut self, cx: &mut Context<Self>) {
        self.keep_views(
            |this, cx| {
                this.install_highlighters(cx);
                this.realign(cx);
                this.install_folds(cx);
            },
            cx,
        );
    }

    /// `SimpleDiffChangeUi.installHighlighter` for each change, on both sides.
    fn install_highlighters(&mut self, cx: &mut Context<Self>) {
        for side in 0..2 {
            self.install_side(side, cx);
        }
        cx.notify();
    }

    fn install_side(&mut self, side: usize, cx: &mut Context<Self>) {
        let highlighters = self.side_highlighters(side, cx);
        self.editors[side].update(cx, |editor, cx| editor.set_highlighters(highlighters, cx));
    }

    fn side_highlighters(&self, side: usize, cx: &mut Context<Self>) -> Vec<RangeHighlighter> {
        let theme = cx.theme();
        let weak = cx.entity().downgrade();
        let mut highlighters = self.inclusion_highlighters(side, cx);
        let aligned = self.aligns(cx);
        let mut previous: Option<&Change> = None;
        for (index, change) in self.changes.iter().enumerate() {
            // `MySimpleDiffChangeUi`: one whose lines are included one by one shows as removed and added ones, without an arrow.
            if let Some(parts) = Self::split_lines(change, side) {
                let kinds = [DiffType::Deleted, DiffType::Inserted];
                for (lines, is_included) in parts {
                    let kind = if lines.is_empty() { kinds[1 - side] } else { kinds[side] };
                    highlighters.extend(line_highlighters(kind, lines, false, !is_included, aligned, theme));
                }
                previous = Some(change);
                continue;
            }
            let kind = change.diff_type();
            let lines = change.lines[side].clone();
            let empty = lines.is_empty();
            let excluded = self.change_list.included().is_some() && change.taken == Taken::None;
            // `LineHighlighterBuilder.done` with `withIgnored` when there are inner fragments and
            // `withExcludedInGutter` for a change the commit leaves out.
            let mut marks = line_highlighters(kind, lines.clone(), change.inner.is_some(), excluded, aligned, theme);
            // `DiffGutterOperation`: the arrow that copies the change to the other side, when that
            // side can be changed (`createAcceptOperation`), on the change's first line here.
            if self.editable[1 - side] {
                let weak = weak.clone();
                let copying = Copying { from: side, appends: ControlKey::is_down(cx) && kind == DiffType::Modified };
                let tooltip = match copying.appends {
                    true => text("action.presentation.diff.append.text", cx).into(),
                    false => {
                        let action = if side == 0 { "Diff.ApplyLeftSide" } else { "Diff.ApplyRightSide" };
                        GutterTooltip { text: self.accept_text(side, cx), appendix: ActionShortcuts::all(action, cx), ..Default::default() }
                    }
                };
                let place = TargetArea::Lines { start_line: lines.start, end_line: lines.start };
                let mut arrow = RangeHighlighter::new(place, ADDITIONAL_SYNTAX_LAYER);
                arrow.gutter_icon = Some(GutterIcon {
                    path: copying.icon().into(),
                    size: GUTTER_ICON_SIZE,
                    tooltip: Some(tooltip),
                    on_click: Rc::new(move |_, cx| {
                        let Some(this) = weak.upgrade() else { return };
                        cx.defer(move |cx| {
                            cx.with_window(this.entity_id(), |window, cx| {
                                this.update(cx, |this, cx| {
                                    // DiffBundle `message.replace.change.command` gets lost: the click already runs in the
                                    // editor's command, which has no name (`EditorImpl.runMouseReleasedCommand`).
                                    this.copy_changes(&[index], copying, None, window, cx);
                                });
                            });
                        });
                    }),
                    unported: false,
                });
                highlighters.push(arrow);
            }
            highlighters.append(&mut marks);
            // `createInlineHighlighter` for each changed word.
            for inner in change.inner.iter().flatten() {
                let inner_kind = DiffType::of(inner[0].is_empty(), inner[1].is_empty());
                highlighters.push(inner_kind.inline(inner[side].clone(), theme));
            }
            // `createNonSquashedChangesSeparator`: a line between two changes that touch.
            if let Some(previous) = previous
                && !empty
                && !previous.lines[side].is_empty()
                && previous.lines[side].end == lines.start
                && lines.start > 0
            {
                let modified = DiffType::Modified.colors(theme);
                let mut separator =
                    RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.start + 1 }, LINE_MARKER_LAYER);
                separator.separator = Some(LineSeparator {
                    line: lines.start,
                    placement: SeparatorPlacement::Top,
                    color: modified.color,
                    double: false,
                    in_gutter: true,
                });
                highlighters.push(separator);
                let mut stripe =
                    RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.start + 1 }, STRIPE_LAYER);
                stripe.stripe_color = modified.marker;
                highlighters.push(stripe);
            }
            previous = Some(change);
        }
        highlighters.extend(self.hovered_box(side, cx));
        highlighters
    }

    /// What taking the text of `side` is called (`SimpleDiffChangeUi.getApplyActionText`).
    fn accept_text(&self, side: usize, cx: &App) -> SharedString {
        if let Some(own) = &self.accept_texts[side] {
            return own.clone();
        }
        // `isDiffForLocalChanges`.
        let is_revert = side == 0 && matches!(self.change_list, ChangeList::Commit(_)) && self.editable == [false, true];
        text(if is_revert { "action.presentation.diff.revert.text" } else { "action.presentation.diff.accept.text" }, cx)
    }

    /// Has taking the text of a side go by another name.
    pub fn set_accept_texts(&mut self, texts: [Option<SharedString>; 2]) {
        self.accept_texts = texts;
    }

    pub(crate) fn set_revision_tooltip(&mut self, side: usize, text: SharedString) {
        self.revision_tooltips[side] = Some(text);
    }

    /// Copies the changes at `indices` to the other side as one command (`replaceChange`, `appendChange`).
    fn copy_changes(
        &mut self,
        indices: &[usize],
        copying: Copying,
        name: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Copying { from, appends } = copying;
        let to = 1 - from;
        if !self.editable[to] {
            return;
        }
        let source = self.editors[from].read(cx).document().clone();
        let target = self.editors[to].read(cx).document().clone();
        let edit = |index: &usize| {
            let change = self.changes.get(*index)?;
            let (taken, mut place) = (change.lines[from].clone(), change.lines[to].clone());
            if appends {
                if taken.is_empty() {
                    return None;
                }
                place = place.end..place.end;
            }
            let (start, end, text) = apply_modification(&target, place, &source, taken)?;
            Some((start..end, text))
        };
        let edits: Vec<_> = indices.iter().filter_map(edit).collect();
        if edits.is_empty() {
            return;
        }
        // An arrow's click gives its own side the focus.
        let has_focus = self.editors[to].focus_handle(cx).contains_focused(window, cx);
        let beside = self.document_beside(to, window, cx);
        // `DiffUtil.executeWriteCommand`.
        let copy = move |editor: &mut Editor, _: &mut Window, cx: &mut Context<Editor>| {
            // `CommandBuilder.commandFinished`: a change of one file while another is in use counts for both.
            if let Some((source, beside)) = beside {
                return source.update(cx, |_, cx| cx.emit(EditorEvent::ReplaceBeside { beside, name, edits }));
            }
            let mut change = |editor: &mut Editor| editor.replace_differences(&edits, cx);
            editor.in_named_command(name, |editor| if has_focus { change(editor) } else { editor.without_focus(change) });
        };
        self.editors[to].update(cx, |editor, cx| editor.change_with_access(copy, window, cx));
    }

    /// The editor with the document of `side`, and the one of the other side's if that is another file and has the focus.
    fn document_beside(&self, side: usize, window: &Window, cx: &App) -> Option<(Entity<Editor>, WeakEntity<Editor>)> {
        let other = 1 - side;
        let has_focus = self.editors[other].focus_handle(cx).contains_focused(window, cx);
        // A part of a document is a text of its own.
        if !has_focus || self.parts.iter().any(Option::is_some) {
            return None;
        }
        let (source, beside) = (self.sources[side].as_ref()?.upgrade()?, self.sources[other].clone()?);
        (source.downgrade() != beside && beside.upgrade().is_some()).then_some((source, beside))
    }

    /// The editor with the document of the side in use, if that is a file's.
    pub fn current_source(&self) -> Option<Entity<Editor>> {
        self.sources[self.current].as_ref().filter(|_| self.parts[self.current].is_none())?.upgrade()
    }

    /// The changes in the lines of a side's carets and selections (`getSelectedChanges`).
    fn selected_changes(&self, side: usize, cx: &App) -> Vec<usize> {
        let selected = self.editors[side].read(cx).selected_lines();
        let changes = self.changes().unwrap_or_default().iter().enumerate();
        changes.filter(|(_, change)| touches(&change.lines[side], &selected)).map(|(index, _)| index).collect()
    }

    pub fn has_selected_change(&self, side: usize, cx: &App) -> bool {
        !self.selected_changes(side, cx).is_empty()
    }

    /// Copies the changes in the lines of the current side's carets and selections (`ApplySelectedChangesActionBase`).
    pub fn copy_selected(&mut self, copying: Copying, window: &mut Window, cx: &mut Context<Self>) {
        // The action has no text yet when its shortcut performs it (`update` with `isFromShortcut`).
        self.copy_selected_as("null", self.current, copying, window, cx);
    }

    /// The same for the side whose context menu it was chosen in.
    pub fn copy_selected_by_menu(&mut self, side: usize, copying: Copying, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.copying_text(copying, cx);
        self.copy_selected_as(&text, side, copying, window, cx);
    }

    fn copy_selected_as(&mut self, action: &str, side: usize, copying: Copying, window: &mut Window, cx: &mut Context<Self>) {
        let name = ActionTexts::message("messages.DiffBundle", "message.use.selected.changes.command", &[action], cx);
        self.copy_changes(&self.selected_changes(side, cx), copying, name, window, cx);
    }

    /// `ReplaceSelectedChangesAction.getText` and `AppendSelectedChangesAction.getText`.
    fn copying_text(&self, copying: Copying, cx: &App) -> SharedString {
        match copying {
            Copying { from, appends: false } => self.accept_text(from, cx),
            Copying { from, .. } if self.editable == [true; 2] => {
                let to = (1 - from).to_string();
                ActionTexts::message("messages.DiffBundle", "action.presentation.diff.append.to.the.side.text", &[&to], cx)
                    .unwrap_or_default()
            }
            _ => text("action.presentation.diff.append.text", cx),
        }
    }

    /// The items of a side's context menu that copy its selected changes (`createEditorPopupChangesActions`): to a side that can
    /// be changed, and only from this one if both can (`ApplySelectedChangesActionBase.isVisible`).
    pub fn copy_items(&self, side: usize, cx: &App) -> Vec<MenuEntry> {
        let enabled = self.has_selected_change(side, cx);
        let shown = |copying: &Copying| self.editable[1 - copying.from] && (!self.editable[copying.from] || copying.from == side);
        let item = |(id, copying): (&'static str, Copying)| {
            MenuEntry::Item(MenuItem {
                enabled,
                shortcut: ActionShortcuts::text(id, cx).map(Into::into),
                icon: MenuIcon::Path(copying.icon().into()),
                ..MenuItem::new(id, self.copying_text(copying, cx))
            })
        };
        Copying::ACTIONS.into_iter().filter(|(_, copying)| shown(copying)).map(item).collect()
    }

    /// The commit includes the file now, or not any more (`LocalChangeListDiffRequest`'s inclusion listener).
    pub fn set_change_list(&mut self, change_list: ChangeList, cx: &mut Context<Self>) {
        if self.change_list != ChangeList::None && self.change_list != change_list {
            self.change_list = change_list;
            self.follow_inclusion(cx);
        }
    }

    pub fn change_list(&self) -> ChangeList {
        self.change_list
    }

    pub fn is_editable(&self, side: usize) -> bool {
        self.editable[side]
    }

    /// The editor whose document a side shows, and which characters of it if not all.
    pub fn document_of(&self, side: usize) -> Option<(Entity<Editor>, Option<Range<usize>>)> {
        let source = self.sources[side].as_ref()?.upgrade()?;
        match &self.parts[side] {
            Some(part) => Some((source, Some(part.range()?))),
            None => Some((source, None)),
        }
    }

    /// Gives the other side the focus (`MyFocusOppositePaneAction`), its caret first put on the line beside this one's when it
    /// `takes_caret`.
    pub fn focus_opposite(&mut self, takes_caret: bool, window: &mut Window, cx: &mut Context<Self>) {
        let caret = self.editors[self.current].read(cx).caret();
        let line = self.transfer_line(self.current, caret.line, cx);
        self.current = 1 - self.current;
        let editor = self.editors[self.current].clone();
        editor.update(cx, |editor, cx| {
            if takes_caret {
                // `LineCol.toOffset`.
                let document = editor.document();
                let line = line.min(document.line_count().saturating_sub(1));
                let column = caret.column.min(document.line_len(line));
                editor.move_caret_to(Position { line, column }, cx);
            }
            editor.make_caret_visible(cx);
        });
        window.focus(&editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// The side where Undo and Redo are: the only one that can be changed, whichever has the focus (`ProxyUndoRedoAction`).
    pub fn undo_side(&self) -> &Entity<Editor> {
        let other = 1 - self.current;
        let is_other = !self.is_one_sided() && self.editable[other] && !self.editable[self.current];
        &self.editors[if is_other { other } else { self.current }]
    }

    /// Undoes or redoes there. Whether it isn't the current side, which does so itself.
    pub fn undo_on_other_side(&self, redo: bool, cx: &mut App) -> bool {
        let side = self.undo_side();
        if side == self.current_editor() {
            return false;
        }
        side.update(cx, |editor, cx| if redo { editor.redo(cx) } else { editor.undo(cx) });
        true
    }

    /// What the Edit menu shows for the side with the focus.
    pub fn edit_menu_state(&self, window: &Window, cx: &App) -> Option<EditMenuState> {
        let state = self.current_editor().read(cx).edit_menu_state(window, cx)?;
        let (undo, redo) = self.undo_side().read(cx).can_undo(cx);
        Some(EditMenuState { in_comparison: true, undo, redo, ..state })
    }

    /// `InitialScrollHelper`: the first comparison scrolls to its first change once the editors
    /// are laid out, as their heights place it; until then, render asks again.
    fn try_initial_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.initial_scroll || !self.ready {
            return false;
        }
        let shown = |side: &usize| self.only.is_none_or(|only| only == *side);
        if [0, 1].iter().filter(|side| shown(side)).any(|side| self.editors[*side].read(cx).painted_bounds().size.height <= px(0.)) {
            return true;
        }
        self.initial_scroll = false;
        let start = match self.start.take() {
            Some(Start::Context(context)) => self.line_in_context(&context, cx).map(|line| Start::Line(1, line)),
            start => start,
        };
        let change = match (start, self.only) {
            (Some(Start::Positions(positions)), _) => {
                self.scroll_to_positions(positions, cx);
                None
            }
            (Some(Start::Line(side, line)), None) => {
                self.go_to_line(side, line, cx);
                None
            }
            // `OnesideTextDiffViewer.scrollToLine`: `DiffUtil.scrollEditor`.
            (Some(Start::Line(side, line)), Some(only)) if side == only => {
                self.editors[only].update(cx, |editor, cx| {
                    let document = editor.document();
                    let offset = document.char_index(line.min(document.line_count().saturating_sub(1)), 0);
                    editor.move_caret_and_center(offset, cx);
                });
                None
            }
            // `SimpleOnesideDiffViewer.doScrollToChange`: the top.
            (_, Some(_)) => None,
            (Some(Start::LastChange), None) => self.changes.last().cloned(),
            (Some(Start::FirstChange | Start::Context(_)) | None, None) => self.changes.first().cloned(),
        };
        if let Some(change) = change {
            self.scroll_to_change(&change, false, cx);
        }
        false
    }

    /// `doScrollToContext`: the line on the right, looked for among the changed lines first.
    fn line_in_context(&self, context: &LineContext, cx: &App) -> Option<usize> {
        let document = self.editors[1].read(cx).document();
        let text_of = |line: usize| {
            let start = document.char_index(line, 0);
            (line, document.text(start, start + document.line_len(line)))
        };
        match self.only {
            Some(0) => None,
            Some(_) => context.find((0..document.line_count()).map(text_of)),
            None => {
                let changed = self.changes.iter().flat_map(|change| change.lines[1].clone());
                context.find(changed.map(text_of)).or_else(|| context.find((0..document.line_count()).map(text_of)))
            }
        }
    }

    /// Has it start elsewhere than at its first change.
    pub fn start_at(&mut self, start: Start) {
        self.start = Some(start);
    }

    /// `getVisiblePositions`.
    pub fn visible_positions(&self, cx: &App) -> VisiblePositions {
        let editors = self.editors.each_ref().map(|editor| editor.read(cx));
        VisiblePositions { carets: editors.map(Editor::caret), points: editors.map(Editor::scroll_position) }
    }

    /// `doScrollToPosition`, neither side following the other.
    fn scroll_to_positions(&mut self, positions: VisiblePositions, cx: &mut Context<Self>) {
        for side in 0..2 {
            self.editors[side].update(cx, |editor, cx| editor.move_caret_to(positions.carets[side], cx));
            self.follow_folds(side, cx);
        }
        self.syncing = true;
        for side in 0..2 {
            self.scroll[side] = self.editors[side].update(cx, |editor, cx| {
                editor.set_scroll_position(positions.points[side], cx);
                editor.scroll_position()
            });
        }
        self.syncing = false;
    }

    /// `TwosideTextDiffViewer.scrollToLine`: the side's caret on the line in the middle of the view, and the other's on the
    /// line beside it.
    fn go_to_line(&mut self, side: usize, line: usize, cx: &mut Context<Self>) {
        let other = self.transfer_line(side, line, cx);
        self.editors[1 - side].update(cx, |editor, cx| editor.move_caret_to_line(other, cx));
        self.follow_folds(1 - side, cx);
        self.current = side;
        self.editors[side].update(cx, |editor, cx| {
            let document = editor.document();
            let offset = document.char_index(line.min(document.line_count().saturating_sub(1)), 0);
            editor.move_caret_and_center(offset, cx);
        });
    }

    /// `SimpleDiffViewer.doScrollToChange`: both carets to the change's first lines and the
    /// change brought into view on both sides.
    fn scroll_to_change(&mut self, change: &Change, animated: bool, cx: &mut Context<Self>) {
        for side in 0..2 {
            let line = change.lines[side].start;
            self.editors[side].update(cx, |editor, cx| editor.move_caret_to_line(line, cx));
        }
        let starts = [change.lines[0].start, change.lines[1].start];
        let ends = [change.lines[0].end, change.lines[1].end];
        self.make_visible(self.current, starts, ends, animated, cx);
    }

    /// `SyncScrollSupportBase.doMakeVisible`: scrolls the master to its target and each other
    /// editor to its own, past the anchors set for the scroll.
    fn make_visible(&mut self, master: usize, starts: [usize; 2], ends: [usize; 2], _animated: bool, cx: &mut Context<Self>) {
        let offsets = self.target_offsets(starts, ends, cx);
        if self.aligns(cx) {
            // `forceSyncVerticalScroll`: the other side scrolls along, and neither to the left.
            let editor = self.editors[master].clone();
            let x = editor.read(cx).scroll_position().x;
            editor.update(cx, |editor, cx| editor.set_scroll_position(point(x, px(offsets[master])), cx));
            return self.visible_area_changed(master, cx);
        }
        let current = self.editors.each_ref().map(|editor| f32::from(editor.read(cx).scroll_position().y));
        let slave = 1 - master;
        self.anchor = Some((
            master,
            Anchor { master_start: current[master], master_end: offsets[master], slave_start: current[slave], slave_end: offsets[slave] },
        ));
        for side in [master, slave] {
            let editor = self.editors[side].clone();
            self.syncing = side == slave;
            editor.update(cx, |editor, cx| {
                // `doScrollHorizontally(masterEditor, 0)` then the vertical scroll.
                editor.set_scroll_position(point(px(0.), px(offsets[side])), cx)
            });
            self.scroll[side] = editor.read(cx).scroll_position();
        }
        self.syncing = false;
        self.anchor = None;
    }

    /// `SyncScrollSupport.getTargetOffsets` with no preferred shift: each range a third of the
    /// way down when it fits with two lines around it, all of them as far down as the one that
    /// can go least, and showing what can be shown when one is at the end.
    fn target_offsets(&self, starts: [usize; 2], ends: [usize; 2], cx: &App) -> [f32; 2] {
        let mut top_offsets = [0f32; 2];
        let mut range_heights = [0f32; 2];
        let mut gap_lines = [0f32; 2];
        let mut editor_heights = [0f32; 2];
        let mut maximum_offsets = [0f32; 2];
        let mut top_shifts = [0f32; 2];
        for side in 0..2 {
            let editor = self.editors[side].read(cx);
            let scroll = f32::from(editor.scroll_position().y);
            let line_height = f32::from(editor.line_height(cx));
            top_offsets[side] = f32::from(editor.line_start_y(starts[side], cx)) + scroll;
            let bottom = f32::from(editor.line_start_y(ends[side] + 1, cx)) + scroll;
            range_heights[side] = bottom - top_offsets[side];
            gap_lines[side] = 2. * line_height;
            editor_heights[side] = f32::from(editor.painted_bounds().size.height);
            maximum_offsets[side] = f32::from(editor.max_scroll_y(cx));
            let can_show = 2. * gap_lines[side] + range_heights[side] <= editor_heights[side];
            let shift = (editor_heights[side] / 3.).floor();
            top_shifts[side] =
                if can_show { (editor_heights[side] - gap_lines[side] - range_heights[side]).min(shift) } else { gap_lines[side] };
        }
        let mut top_shift = top_shifts[0].min(top_shifts[1]);
        top_shift = top_shift.min(top_offsets[0].min(top_offsets[1]));
        let mut offsets = [0f32; 2];
        let mut enough_space = true;
        for side in 0..2 {
            offsets[side] = top_offsets[side] - top_shift;
            enough_space &= maximum_offsets[side] > offsets[side];
        }
        if enough_space {
            return offsets;
        }
        let mut top_shift = 0f32;
        for side in 0..2 {
            top_shift = top_shift.max(top_offsets[side] - maximum_offsets[side]);
        }
        for side in 0..2 {
            offsets[side] =
                top_offsets[side] - top_shift + (top_shift + range_heights[side] + gap_lines[side] - editor_heights[side]).max(0.);
            offsets[side] = offsets[side].min(top_offsets[side] - gap_lines[side]);
        }
        offsets
    }

    /// `TwosideSyncScrollSupport.visibleAreaChanged`: when an editor scrolls by itself, the other
    /// follows (`ScrollHelper.visibleAreaChanged`).
    fn visible_area_changed(&mut self, side: usize, cx: &mut Context<Self>) {
        let position = self.editors[side].read(cx).scroll_position();
        let old = std::mem::replace(&mut self.scroll[side], position);
        let is_enabled = || self.aligns(cx) || self.settings(cx).sync_scroll;
        if self.syncing || old == position || !self.ready || self.only.is_some() || !is_enabled() {
            return;
        }
        self.syncing = true;
        let slave = 1 - side;
        if position.x != old.x {
            let editor = self.editors[slave].clone();
            let y = editor.read(cx).scroll_position().y;
            editor.update(cx, |editor, cx| editor.set_scroll_position(point(position.x, y), cx));
        }
        if position.y != old.y {
            self.sync_vertical_scroll(side, cx);
        }
        self.scroll[slave] = self.editors[slave].read(cx).scroll_position();
        self.syncing = false;
        cx.notify();
    }

    /// `ScrollHelper.syncVerticalScroll`: the line a third of the way down the master's view (or
    /// less near the top) carried over to the slave, at the same height, and kept from moving
    /// less than a line in a block the slave has fewer lines of.
    fn sync_vertical_scroll(&mut self, master: usize, cx: &mut Context<Self>) {
        let slave = 1 - master;
        let (master_editor, slave_editor) = (self.editors[master].read(cx), self.editors[slave].read(cx));
        if master_editor.document().len_chars() == 0 {
            return;
        }
        let line_height = f32::from(master_editor.line_height(cx)) as i32;
        let view_y = f32::from(master_editor.scroll_position().y) as i32;
        let view_height = f32::from(master_editor.painted_bounds().size.height) as i32;
        let (offset, only_forward, only_backward) = match self.anchor.filter(|(side, _)| *side == master) {
            // `forceSyncVerticalScroll`.
            _ if self.aligns(cx) => (view_y, false, false),
            Some((_, anchor)) => {
                let progress = if anchor.master_start == anchor.master_end || view_y as f32 == anchor.master_end {
                    1.
                } else {
                    (view_y as f32 - anchor.master_start) / (anchor.master_end - anchor.master_start)
                };
                ((anchor.slave_start + ((anchor.slave_end - anchor.slave_start) * progress).trunc()) as i32, false, false)
            }
            None => {
                let middle_y = (view_height / 3).min(view_y);
                let master_offset = view_y + middle_y;
                let master_row = (master_offset / line_height.max(1)) as usize;
                let converted = self.transfer_row(master, master_row, cx);
                let slave_offset = converted as i32 * line_height;
                let master_raw = master_row as i32 * line_height;
                let correction = (master_offset - master_raw) % line_height.max(1);
                let backward = correction < line_height / 2 && master_row > 0 && converted == self.transfer_row(master, master_row - 1, cx);
                let forward = correction > line_height / 2 && converted == self.transfer_row(master, master_row + 1, cx);
                (slave_offset - middle_y + correction, forward, backward)
            }
        };
        let current = f32::from(slave_editor.scroll_position().y) as i32;
        // `doScrollVertically`: a move within a line is dropped in a block that doesn't move on.
        if ((only_forward && offset > current) || (only_backward && offset < current)) && (offset - current).abs() < line_height {
            return;
        }
        let x = slave_editor.scroll_position().x;
        self.editors[slave].update(cx, |editor, cx| editor.set_scroll_position(point(x, px(offset as f32)), cx));
    }

    /// `ScrollHelper.transferVisualLine`: a row of `master` to the other side's row, by the rows where the lines around it start.
    fn transfer_row(&self, master: usize, row: usize, cx: &App) -> usize {
        let line = self.editors[master].read(cx).line_of_row(row, cx);
        let (start, end) = self.lines_around(master, line, cx);
        let rows = |(own, other): (usize, usize)| {
            (self.editors[master].read(cx).row_of_line(own, cx), self.editors[1 - master].read(cx).row_of_line(other, cx))
        };
        transfer(row, rows(start), rows(end))
    }

    /// `BaseSyncScrollable.transferLine` over the changes: a line of `master` to the other side's line.
    fn transfer_line(&self, master: usize, line: usize, cx: &App) -> usize {
        let (start, end) = self.lines_around(master, line, cx);
        transfer(line, start, end)
    }

    /// `BaseSyncScrollable.getRange` (`MySyncScrollable.processHelper`): the lines of `master` and of the other side that
    /// belong together, last before `line` and first from it on.
    fn lines_around(&self, master: usize, line: usize, cx: &App) -> ((usize, usize), (usize, usize)) {
        let slave = 1 - master;
        let counts = self.editors.each_ref().map(|editor| editor.read(cx).document().line_count());
        if self.changes.is_empty() {
            // `idRange`.
            return ((line, line), (line + 1, line + 1));
        }
        // `ScrollHelper.process` over the boundaries: the last pair at or past the line and the
        // one before it.
        let mut previous = (0usize, 0usize);
        let mut current = (0usize, 0usize);
        let mut process = |pair: [usize; 2]| {
            previous = current;
            current = (pair[master], pair[slave]);
            line > pair[master]
        };
        let mut done = !process([0, 0]);
        for change in self.changes.iter() {
            if done {
                break;
            }
            done = !process([change.lines[0].start, change.lines[1].start]) || !process([change.lines[0].end, change.lines[1].end]);
        }
        if !done {
            process(counts);
        }
        (previous, current)
    }

    /// The settings of the comparisons in its place.
    pub(crate) fn settings(&self, cx: &App) -> TextDiffSettings {
        TextDiffSettings::of(self.place, cx)
    }

    /// The settings as the menus show them: lines may be wrapped only because some are very long.
    pub(crate) fn shown_settings(&self, cx: &App) -> TextDiffSettings {
        let settings = self.settings(cx);
        let is_forced = self.wraps_by_force || self.editors.iter().any(|editor| editor.read(cx).has_forced_wraps());
        TextDiffSettings { soft_wraps: settings.soft_wraps || is_forced, ..settings }
    }

    /// Switches what a menu of the comparison shows or hides (`EditorSettingToggleAction.setSelected`), for its own sides and
    /// those opened later. Whether `action` does so.
    pub fn toggle_option(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.shown_settings(cx).option(action).map(|option| !*option) else { return false };
        let mut settings = self.settings(cx);
        if action == "EditorToggleUseSoftWraps" {
            self.wraps_by_force = false;
        }
        if let Some(option) = settings.option(action) {
            *option = shown;
        }
        settings.set(cx);
        jolt_settings::save(cx);
        // `enterDisableScrollSection`.
        self.syncing = true;
        for (editor, scroll) in self.editors.iter().zip(&mut self.scroll) {
            editor.update(cx, |editor, cx| {
                if !editor.show_decoration(action, shown, cx) && editor.soft_wraps() != shown {
                    editor.toggle_soft_wraps(shown, window, cx);
                }
                *scroll = editor.scroll_position();
            });
        }
        self.syncing = false;
        cx.notify();
        true
    }

    /// What is marked within the lines that differ (`TextDiffSettings.highlightPolicy`).
    pub fn highlight_policy(&self) -> HighlightPolicy {
        self.policies.highlight
    }

    /// Chooses it, for this comparison alone. False if it is already chosen.
    pub fn set_highlight_policy(&mut self, policy: HighlightPolicy, cx: &mut Context<Self>) -> bool {
        let is_new = self.policies.highlight != policy;
        if is_new {
            self.policies.highlight = policy;
            self.schedule_rediff(cx);
        }
        is_new
    }

    /// Whether differences were left out, so that there are none (`DiffUtil.getStatusText`).
    pub fn ignores_all(&self) -> bool {
        self.ready && self.changes.is_empty() && !self.equal && !self.too_big
    }

    /// The caret's line on the current side (`getCurrentEditor().getCaretModel()`).
    fn caret_line(&self, cx: &App) -> usize {
        self.editors[self.current].read(cx).caret().line
    }

    /// Shows `hint` in the current editor at the middle of the viewer, above the change the caret is in or, for `next`, below
    /// it (`DiffRequestProcessor.notifyMessage`); without a change it is the caret's line.
    pub fn show_hint_at_change(&self, hint: EditorHint, next: bool, cx: &mut App) {
        let caret = self.caret_line(cx);
        let editor = &self.editors[self.current];
        let lines = if self.is_one_sided() {
            0..editor.read(cx).document().line_count()
        } else {
            let changes = self.changes().into_iter().flatten().map(|change| change.lines[self.current].clone());
            // `DiffUtil.isSelectedByLine`.
            let mut selected = changes.filter(|lines| lines.contains(&caret) || lines.is_empty() && lines.start == caret);
            selected.next().unwrap_or(caret..caret + 1)
        };
        let [left, right] = self.editors.each_ref().map(|editor| editor.read(cx).painted_bounds());
        let content = if self.is_one_sided() { editor.read(cx).painted_bounds() } else { left.union(&right) };
        let middle = content.left() + (content.size.width / 2.).floor();
        editor.update(cx, |editor, cx| {
            let y = editor.line_start_y(if next { lines.end } else { lines.start }, cx);
            editor.show_hint_in_view(hint, gpui::point(middle - editor.painted_bounds().left(), y), cx);
        });
    }

    /// `PrevNextDifferenceIterableBase.canGoNext` and `canGoPrev`, by the current side's caret.
    pub fn can_step(&self, next: bool, cx: &App) -> bool {
        let Some(changes) = self.changes() else { return false };
        if changes.is_empty() {
            return false;
        }
        let side = self.current;
        let line = self.caret_line(cx);
        if next {
            let count = self.editors[side].read(cx).document().line_count().max(1);
            line != count - 1 && changes[changes.len() - 1].lines[side].start > line
        } else {
            let first = &changes[0].lines[side];
            line != 0 && first.end <= line && first.start < line
        }
    }

    /// `goNext` and `goPrev`: to the next change below the caret, or the last one above it.
    pub fn step(&mut self, next: bool, cx: &mut Context<Self>) {
        if !self.can_step(next, cx) {
            return;
        }
        let side = self.current;
        let line = self.caret_line(cx);
        let changes = self.changes.clone();
        let target = if next {
            changes.iter().find(|change| change.lines[side].start > line)
        } else {
            changes.iter().enumerate().find_map(|(i, change)| {
                let after = changes.get(i + 1);
                after.is_none_or(|next| next.lines[side].end > line || next.lines[side].start >= line).then_some(change)
            })
        };
        if let Some(change) = target.cloned() {
            self.scroll_to_change(&change, true, cx);
        }
    }

    /// The side of the editor last focused.
    pub fn current_side(&self) -> usize {
        self.current
    }

    /// The side to focus (`processContextHints`), if both show.
    pub fn set_current_side(&mut self, side: usize) {
        self.current = self.only.unwrap_or(side);
    }

    /// Whether one of its editors has the focus.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.editors.iter().any(|editor| editor.focus_handle(cx).contains_focused(window, cx))
    }

    pub fn editors(&self) -> &[Entity<Editor>; 2] {
        &self.editors
    }

    /// The editor last focused.
    pub fn current_editor(&self) -> &Entity<Editor> {
        &self.editors[self.current]
    }

    /// What Jump to Source opens for the caret (`TwosideTextDiffViewer.getNavigatable`): the current side if it `has_file`, else
    /// the caret's line carried over to the other one. The side, the place in its text, and that text unless it is the file's
    /// own document.
    pub fn source_place(&self, has_file: [bool; 2], cx: &App) -> Option<(usize, Position, Option<String>)> {
        let mut side = self.current;
        let mut place = self.editors[side].read(cx).caret();
        if !has_file[side] {
            place.line = self.transfer_line(side, place.line, cx);
            side = 1 - side;
        }
        has_file[side].then(|| self.place_in_source(side, place, cx))
    }

    /// A place of a side in its file: the side, the place in its text, and that text unless it is the file's own document.
    pub fn place_in_source(&self, side: usize, mut place: Position, cx: &App) -> (usize, Position, Option<String>) {
        let Some(source) = self.sources[side].as_ref().and_then(WeakEntity::upgrade) else {
            return (side, place, Some(self.editors[side].read(cx).document().contents()));
        };
        // `DocumentFragmentContent.getNavigatable`.
        if let Some(range) = self.parts[side].as_ref().and_then(|part| part.range()) {
            place.line += source.read(cx).document().position_of(range.start).0;
        }
        (side, place, None)
    }

    /// The divider between the editors (`MyDividerPainter`): the left gutter's background, and a
    /// polygon joining each change's lines on the two sides (`DiffDividerDrawUtil.paintPolygons`).
    /// The room between the sides, `above` and `below` of which are beside their breadcrumbs.
    fn divider(&self, title_height: f32, [above, below]: [f32; 2], cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = jolt_ui::current_theme::editor::background(theme);
        let separator = title_separator_color(theme);
        let has_boxes = self.change_list.included().is_some();
        let aligned = self.aligns(cx);
        let mut polygons = Vec::new();
        let editors = self.editors.each_ref().map(|editor| editor.read(cx));
        let heights = editors.each_ref().map(|editor| f32::from(editor.painted_bounds().size.height));
        let changes = self.changes.iter().flat_map(|change| {
            let [left, right] = change.lines.clone();
            // `MySimpleDiffChangeUi.drawDivider`: the lines that are gone, and those that are new.
            if matches!(change.taken, Taken::Lines(_)) {
                let parts = [[left.clone(), right.start..right.start], [left.end..left.end, right]];
                return parts.map(|lines| (!lines.iter().all(Range::is_empty)).then_some((lines, false)));
            }
            [Some(([left, right], has_boxes && change.taken == Taken::None)), None]
        });
        for (lines, excluded) in changes.flatten() {
            let kind = DiffType::of(lines[0].is_empty(), lines[1].is_empty());
            let colors = kind.colors(theme);
            // `ExcludablePainter`: a change the commit leaves out filled with its ignored color
            // and outlined; otherwise `DefaultPainter`'s plain fill, also for any aligned one (`processAligned`).
            let (fill, border) = if excluded && !aligned { (colors.ignored, Some(colors.color)) } else { (colors.color, None) };
            let range = [0, 1].map(|side| marker_paint_range(editors[side], lines[side].clone(), cx));
            // `DividerPaintableHandlerImpl.process`: only changes in view on either side.
            if range[0].1 < 0. && range[1].1 < 0. {
                continue;
            }
            if range[0].0 > heights[0] && range[1].0 > heights[1] {
                break;
            }
            let polygon = DividerPolygon { start1: range[0].0, end1: range[0].1, start2: range[1].0, end2: range[1].1, fill, border };
            polygons.push(if aligned && kind != DiffType::Modified { polygon.with_aligned_height() } else { polygon });
        }
        let connectors = self.connectors(cx);
        let titled = title_height > 0.;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                // `DiffSplitter.paintTitleSeparator` in Islands themes: the titles' bottom line
                // carried across the divider.
                if titled {
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            point(bounds.origin.x, bounds.origin.y + px(title_height - 1.)),
                            gpui::size(bounds.size.width, px(1.)),
                        ),
                        separator,
                    ));
                }
                // `getDividerGraphics`: beside the left editor.
                let top = point(bounds.origin.x, bounds.origin.y + px(title_height + above));
                let area = gpui::Bounds::from_corners(top, bounds.bottom_right() - point(px(0.), px(below)));
                window.paint_quad(gpui::fill(area, background));
                let width = f32::from(area.size.width);
                window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
                    for polygon in &polygons {
                        polygon.paint(area.origin, width, area, window, cx);
                    }
                    for connector in &connectors {
                        connector.paint(area, window, cx);
                    }
                });
            },
        )
        .size_full()
    }

    /// A side's title (`DiffContentPanel.setTitle`): `Diff.ContentTitle.insets` around it and, in
    /// Islands themes, a line under it.
    fn title(&self, side: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let insets = title_insets(theme);
        let islands = theme.is_islands();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let foreground = jolt_ui::current_theme::editor::foreground(theme);
        let path_color = jolt_ui::current_theme::window::info_foreground(theme);
        let title = &self.titles[side];
        let read_only = self.locked[side];
        let revision_width = f32::from(jolt_ui::text_metrics::java_string_width(&title.revision, &font, size, window));
        let mut row = div().flex().items_center().h(px(TITLE_LABEL_HEIGHT)).whitespace_nowrap().overflow_hidden();
        // `ExcludeAllCheckboxPanel` for a local change: the check box over the gutter's.
        let has_no_ranges = self.ready && !self.too_big && self.equal;
        if side == 1 && !has_no_ranges && self.change_list.included().is_some() {
            let gutter = self.editors[1].read(cx).gutter_icons_x(cx);
            let width = (gutter.1 + 2.).max(GUTTER_ICON_SIZE);
            let x = (gutter.0 + 2. - insets.left).min(width - GUTTER_ICON_SIZE).max(0.);
            // `doLayout`: centered by whole pixels.
            let y = ((TITLE_LABEL_HEIGHT - GUTTER_ICON_SIZE) / 2.).floor();
            row = row.children(self.check_box_for_all([x, y, width], cx));
        }
        if side == 1 && self.change_list != ChangeList::None {
            row = row.child(div().flex_none().w(px(CHECK_BOX_TITLE_GAP)));
        }
        if read_only {
            row = row
                // The label's icon, by whole pixels.
                .child(
                    div()
                        .flex_none()
                        .w(px(LOCK_SIZE))
                        .h(px(TITLE_LABEL_HEIGHT))
                        .pt(px(jolt_ui::text_metrics::centered(TITLE_LABEL_HEIGHT, LOCK_SIZE)))
                        .child(jolt_ui::icon(READ_ONLY_ICON).size(px(LOCK_SIZE))),
                );
        }
        let label = |part: &'static str| (part, side);
        let revision = match title.label {
            RevisionLabel::Copyable => {
                CopyableLabel::new(label("diff-revision"), title.revision.clone()).color(foreground).into_any_element()
            }
            RevisionLabel::Plain => div().text_color(foreground).child(title.revision.clone()).into_any_element(),
            RevisionLabel::Pane => WrappedText::new(vec![Run::new(title.revision.clone(), font.clone(), foreground)], f32::MAX, size)
                .selectable(Selectable::new(label("diff-revision"), SelectableKind::TextPane))
                .into_any_element(),
        };
        let revision_box = div().id(label("diff-revision-box")).h_full().overflow_hidden().flex().items_center().child(revision);
        // `ContentRevisionLabel.setRevisionTooltip`.
        let commit = self.revision_tooltips[side].clone();
        let commit = jolt_ui::help_tooltip::HelpTooltip::by_place(move |_, _| commit.clone());
        let in_box = |revision: gpui::Stateful<gpui::Div>| commit.wrap(revision, label("diff-revision-tooltip"));
        row = match &title.path {
            Some(path) => {
                let caret_width = if title.label == RevisionLabel::Plain { 0. } else { jolt_ui::text_metrics::TEXT_PANE_CARET_WIDTH };
                let text = SharedString::from(jolt_ui::notification_balloon::escape_html(title.full_path.as_ref().unwrap_or(path)));
                let tooltip = jolt_ui::help_tooltip::HelpTooltip::by_place(move |_, _| Some(text.clone()));
                // The label takes the rest of the row.
                let path = CopyableLabel::path(label("diff-path-text"), path.clone()).color(path_color);
                let path = div().id(label("diff-path")).flex_1().min_w_0().h_full().child(path);
                let width = revision_width + caret_width + REVISION_LABEL_IPAD;
                row.child(in_box(revision_box.flex_none().w(px(width)))).child(tooltip.wrap(path, label("diff-path-tooltip")))
            }
            None => row.child(in_box(revision_box.flex_1().min_w_0())),
        };
        // `createTitle`: the labels take their room first.
        let row = div().flex().items_center().h(px(TITLE_LABEL_HEIGHT)).w_full().whitespace_nowrap().child(row.flex_1().min_w_0());
        let row = row.children(self.format_labels(side, foreground, window, cx));
        div()
            .flex_none()
            .w_full()
            .pt(px(insets.top))
            .pb(px(insets.bottom))
            .pl(px(insets.left))
            .pr(px(insets.right))
            .when(islands, |d| d.border_b_1().border_color(title_separator_color(theme)))
            .font(font)
            .text_size(size)
            .child(row)
            .into_any_element()
    }
}

/// A `JBLabel`'s height in the UI font (16 + the font's leading): the title's.
const TITLE_LABEL_HEIGHT: f32 = 17.;

/// `DiffUtil.getContentTitleBorderInsets` (`Diff.ContentTitle.insets`, top, left, bottom, right).
struct TitleInsets {
    top: f32,
    left: f32,
    bottom: f32,
    right: f32,
}

fn title_insets(theme: &Theme) -> TitleInsets {
    let insets = theme.insets("Diff.ContentTitle.insets", jolt_ui::Insets::new(2, 4, 0, 4));
    TitleInsets {
        top: f32::from(insets.top),
        left: f32::from(insets.left),
        bottom: f32::from(insets.bottom),
        right: f32::from(insets.right),
    }
}

/// `DiffUtil.getContentTitleSeparatorColor`: the scheme's `TEARLINE_COLOR`, else `JBColor.border`.
fn title_separator_color(theme: &Theme) -> Hsla {
    theme.scheme_color("TEARLINE_COLOR").unwrap_or_else(|| theme.color_or("Borders.color", 0x393B40))
}

/// `LineHighlighterBuilder.done`: the marks of a change's lines on one side, that of the lines themselves first. `ignored` with
/// changed words in them, and `excluded` when the commit leaves them out.
fn line_highlighters(
    kind: DiffType,
    lines: Range<usize>,
    ignored: bool,
    excluded: bool,
    aligned: bool,
    theme: &Theme,
) -> Vec<RangeHighlighter> {
    let colors = kind.colors(theme);
    let mut line = kind.lines(lines.clone(), ignored, theme);
    if let Some(marker) = &mut line.gutter {
        marker.aligned_sides = aligned;
        if excluded {
            marker.gutter_mode = PaintMode::EXCLUDED_GUTTER;
        }
    }
    let mut marks = vec![line];
    // An empty range is a double line where its neighbors meet, unless there is a gap.
    if lines.is_empty() && !aligned {
        let (line, placement) = if lines.start == 0 { (0, SeparatorPlacement::Top) } else { (lines.start - 1, SeparatorPlacement::Bottom) };
        let mut separator = RangeHighlighter::new(TargetArea::Lines { start_line: line, end_line: line + 1 }, LINE_MARKER_LAYER);
        separator.separator = Some(LineSeparator { line, placement, color: colors.color, double: true, in_gutter: false });
        marks.push(separator);
    }
    if let Some(marker) = colors.marker {
        let mut stripe = RangeHighlighter::new(TargetArea::Lines { start_line: lines.start, end_line: lines.end }, STRIPE_LAYER);
        stripe.stripe_color = Some(marker);
        marks.push(stripe);
    }
    marks
}

/// `BaseSyncScrollable.transferLine`: a line between two pairs of lines that belong together, on the other side.
fn transfer(line: usize, (start1, start2): (usize, usize), (end1, end2): (usize, usize)) -> usize {
    match line {
        line if line == start1 => start2,
        line if line == end1 => end2,
        line if line > end1 => line - end1 + end2,
        line => (start2 + line.saturating_sub(start1)).min(end2),
    }
}

/// `DiffDrawUtil.getGutterMarkerPaintRange` plus `getEditorTopOffset`: a block's top and bottom
/// from the editor's top; an empty block sits where its neighbors meet.
fn marker_paint_range(editor: &Editor, lines: Range<usize>, cx: &App) -> (f32, f32) {
    if lines.is_empty() {
        let y = if lines.start == 0 { editor.line_area_y(0, true, cx) + px(1.) } else { editor.line_area_y(lines.start - 1, false, cx) };
        (y.into(), y.into())
    } else {
        (f32::from(editor.line_y(lines.start, true, cx)), f32::from(editor.line_y(lines.end - 1, false, cx)))
    }
}

/// `DiffDividerDrawUtil.DividerPolygon`: from a block's top and bottom on the left to its top and
/// bottom on the right.
struct DividerPolygon {
    start1: f32,
    end1: f32,
    start2: f32,
    end2: f32,
    fill: Hsla,
    border: Option<Hsla>,
}

impl DividerPolygon {
    /// `paint` with a curve (`DiffDrawUtil.drawCurveTrapezium`): a block under two pixels high is
    /// a line a pixel above it; the fill, a one pixel curve through its middle so it never thins
    /// out, then the border's two curves.
    fn paint(&self, origin: Point<Pixels>, width: f32, clip: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        use jolt_ui::java2d::{Paint, Stroke, paint_path};
        let (start1, end1) = if self.end1 - self.start1 < 2. { (self.start1 - 1., self.start1) } else { (self.start1, self.end1 - 1.) };
        let (start2, end2) = if self.end2 - self.start2 < 2. { (self.start2 - 1., self.start2) } else { (self.start2, self.end2 - 1.) };
        let (x, y) = (f32::from(origin.x), f32::from(origin.y));
        let shift = |segments: Vec<jolt_ui::java2d::Segment>| segments.into_iter().map(|s| translated(s, x, y)).collect::<Vec<_>>();
        paint_path(
            &shift(curve_path(0., width, start1, start2, end1 + 1., end2 + 1.)),
            Paint { fill: Some(self.fill), stroke: None, normalize: jolt_ui::java2d::StrokeControl::Pure },
            clip,
            window,
            cx,
        );
        // Strokes are normalized (`setupAAPainting`'s `VALUE_STROKE_NORMALIZE`); fills aren't.
        paint_path(
            &shift(curve(0., width, ((start1 + end1) / 2.).trunc(), ((start2 + end2) / 2.).trunc(), true)),
            Paint { fill: None, stroke: Some(Stroke::new(self.fill, 1.)), normalize: jolt_ui::java2d::StrokeControl::Normalize },
            clip,
            window,
            cx,
        );
        if let Some(border) = self.border {
            // `drawCurveLine`: a nearly flat line filled a pixel high where a one pixel stroke is
            // more than a device pixel (`isThickSimpleStroke`), as `drawChunkBorderLine`'s;
            // otherwise stroked.
            let thick = window.scale_factor() > 1.;
            for (y1, y2) in [(start1, start2), (end1, end2)] {
                let high_slope = width < (y2 - y1).abs();
                if high_slope || !thick {
                    paint_path(
                        &shift(curve(0., width, y1, y2, true)),
                        Paint { fill: None, stroke: Some(Stroke::new(border, 1.)), normalize: jolt_ui::java2d::StrokeControl::Normalize },
                        clip,
                        window,
                        cx,
                    );
                } else {
                    paint_path(
                        &shift(curve_path(0., width, y1, y2, y1 + 1., y2 + 1.)),
                        Paint { fill: Some(border), stroke: None, normalize: jolt_ui::java2d::StrokeControl::Pure },
                        clip,
                        window,
                        cx,
                    );
                }
            }
        }
    }
}

fn translated(segment: jolt_ui::java2d::Segment, dx: f32, dy: f32) -> jolt_ui::java2d::Segment {
    use jolt_ui::java2d::Segment::*;
    match segment {
        Move(x, y) => Move(x + dx, y + dy),
        Line(x, y) => Line(x + dx, y + dy),
        Cubic([a, b, c, d, e, f]) => Cubic([a + dx, b + dy, c + dx, d + dy, e + dx, f + dy]),
        Close => Close,
    }
}

/// `DiffDrawUtil.makeCurve`: a cubic from `(x1, y1)` to `(x2, y2)` leaving and arriving level.
fn curve(x1: f32, x2: f32, y1: f32, y2: f32, forward: bool) -> Vec<jolt_ui::java2d::Segment> {
    use jolt_ui::java2d::Segment::*;
    let width = x2 - x1;
    // A level curve is the line it lies on: drawn as one, the rasterizer leaves no seams
    // where it would flatten the cubic.
    if y1 == y2 {
        return if forward { vec![Move(x1, y1), Line(x2, y2)] } else { vec![Move(x2, y2), Line(x1, y1)] };
    }
    if forward {
        vec![Move(x1, y1), Cubic([x1 + width * CTRL_PROXIMITY_X, y1, x1 + width * (1. - CTRL_PROXIMITY_X), y2, x1 + width, y2])]
    } else {
        vec![Move(x1 + width, y2), Cubic([x1 + width * (1. - CTRL_PROXIMITY_X), y2, x1 + width * CTRL_PROXIMITY_X, y1, x1, y1])]
    }
}

/// `DiffDrawUtil.makeCurvePath`: the top curve forward, the bottom one back, closed.
fn curve_path(x1: f32, x2: f32, y11: f32, y12: f32, y21: f32, y22: f32) -> Vec<jolt_ui::java2d::Segment> {
    use jolt_ui::java2d::Segment::*;
    let mut path = curve(x1, x2, y11, y12, true);
    // `Path2D.append(shape, true)`: the second curve's move becomes a line.
    let mut back = curve(x1, x2, y21, y22, false);
    if let Some(Move(mx, my)) = back.first().copied() {
        back[0] = Line(mx, my);
    }
    path.extend(back);
    path.push(Close);
    path
}

/// `DiffUtil.getLinesRange` without the last line break: from the first line's start to the
/// last line's end; an empty range sits at its line's start, or the text's end past the last.
pub(super) fn lines_range(document: &Document, lines: Range<usize>) -> Range<usize> {
    let count = document.line_count();
    if lines.is_empty() {
        let offset = if lines.start < count { document.char_index(lines.start, 0) } else { document.len_chars() };
        return offset..offset;
    }
    let last = lines.end - 1;
    document.char_index(lines.start, 0)..document.char_index(last, 0) + document.line_len(last)
}

/// `DiffUtil.applyModification`: the replacement that puts `source`'s lines in place of
/// `target`'s, as the characters to replace and the text: inserted lines take a line break
/// after them (before them at the end), deleted ones take one of their neighbors'.
pub(super) fn apply_modification(
    target: &Document,
    lines: Range<usize>,
    source: &Document,
    source_lines: Range<usize>,
) -> Option<(usize, usize, String)> {
    if lines.is_empty() && source_lines.is_empty() {
        return None;
    }
    let content = || {
        let range = lines_range(source, source_lines.clone());
        source.text(range.start, range.end)
    };
    let len = target.len_chars();
    Some(if lines.is_empty() {
        // `insertLines`.
        if lines.start == target.line_count() {
            (len, len, format!("\n{}", content()))
        } else {
            let at = target.char_index(lines.start, 0);
            (at, at, format!("{}\n", content()))
        }
    } else if source_lines.is_empty() {
        // `deleteLines`.
        let range = lines_range(target, lines);
        let (mut start, mut end) = (range.start, range.end);
        if start > 0 {
            start -= 1;
        } else if end < len {
            end += 1;
        }
        (start, end, String::new())
    } else {
        // `replaceLines`.
        let range = lines_range(target, lines);
        (range.start, range.end, content())
    })
}

/// A text of `DiffBundle`.
fn text(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.DiffBundle", key, &[], cx).unwrap_or_default()
}

impl Render for SimpleDiffViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.realign(cx);
        self.update_breadcrumbs(cx);
        if self.initial_scroll && self.ready {
            // Once this frame has laid out the editors.
            cx.defer_in(window, |this, _, cx| {
                if this.try_initial_scroll(cx) {
                    cx.notify();
                }
            });
        }
        let theme = cx.theme();
        let background = jolt_ui::current_theme::editor::background(theme);
        let insets = title_insets(theme);
        let islands = theme.is_islands();
        let title_height = insets.top + TITLE_LABEL_HEIGHT + insets.bottom + if islands { 1. } else { 0. };
        // `DiffContentLayout`.
        let [left_breadcrumbs, right_breadcrumbs] = [self.breadcrumbs(0, cx), self.breadcrumbs(1, cx)];
        let panel = |title: gpui::AnyElement, [above, below]: [Option<gpui::Div>; 2], editor: gpui::AnyElement| {
            let editor = div().flex_1().min_h_0().flex().child(editor);
            div().size_full().flex().flex_col().bg(background).child(title).children(above).child(editor).children(below)
        };
        if let Some(side) = self.only {
            return div().size_full().child(panel(
                self.title(side, window, cx),
                if side == 0 { left_breadcrumbs } else { right_breadcrumbs },
                self.editors[side].clone().into_any_element(),
            ));
        }
        let [left_title, right_title] = [self.title(0, window, cx), self.title(1, window, cx)];
        // `GutterCheckboxMouseMotionListener`.
        let over = |side: usize, cx: &mut Context<Self>| {
            let moved = cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none() {
                    this.mouse_over(Some((side, event.position)), cx);
                }
            });
            // The other side may have it already.
            let left = cx.listener(move |this, is_over: &bool, _, cx| {
                if !is_over && this.hovered_line.is_some_and(|(at, _)| at == side) {
                    this.mouse_over(None, cx);
                }
            });
            div().id(("diff-side", side)).size_full().flex().on_mouse_move(moved).on_hover(left).child(self.editors[side].clone())
        };
        let [left_editor, right_editor] = [over(0, cx).into_any_element(), over(1, cx).into_any_element()];
        let divider = self.divider(title_height, self.breadcrumbs_beside_divider(cx), cx).into_any_element();
        let right = self.editors[1].clone();
        let banner = self.notification.map(|notification| {
            use jolt_ui::popup_menu::ActionTexts;
            let text = |key: &str, cx: &App| ActionTexts::message("messages.DiffBundle", key, &[], cx).unwrap_or_default();
            let (status, key) = notification.look(self.format_differences(cx));
            // `DiffNotifications.createNotification`: "Hide" takes it away until the next comparison.
            let hide = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                this.notification = None;
                cx.notify();
            });
            EditorNotificationPanel::new("diff-notification", status, text(key, cx)).flat().link_with_tooltip(
                text("button.hide.notification", cx),
                text("hide.this.notification", cx),
                hide,
            )
        });
        let splitter = jolt_ui::splitter::Splitter::new(
            "diff-splitter",
            false,
            0.5,
            panel(left_title, left_breadcrumbs, left_editor),
            panel(right_title, right_breadcrumbs, right_editor),
        )
        .divider(
            jolt_editor::diff_line_separator::DIVIDER_WIDTH,
            div()
                .id("diff-divider")
                .size_full()
                // `redispatchWheelEventsTo`: the wheel over the divider scrolls the right editor.
                .on_scroll(move |event, window, cx| {
                    right.update(cx, |editor, cx| editor.scroll_by_wheel(event, window, cx));
                })
                .child(divider),
        );
        div().size_full().flex().flex_col().children(banner).child(div().flex_1().min_h_0().child(splitter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn tells_only_of_what_takes_long(cx: &mut gpui::TestAppContext) {
        for (takes, told) in [(0, false), (299, false), (301, true)] {
            let executor = cx.executor();
            let task = cx.background_spawn(async move {
                executor.timer(Duration::from_millis(takes)).await;
                takes
            });
            let was_told = Rc::new(std::cell::Cell::new(false));
            let tell = was_told.clone();
            let found = cx.spawn(async move |mut cx| try_wait(task, SLOW, |_| tell.set(true), &mut cx).await);
            cx.run_until_parked();
            for _ in 0..2 {
                cx.advance_clock(Duration::from_millis(300));
                cx.run_until_parked();
            }
            assert_eq!((found.await, was_told.get()), (takes, told));
        }
    }

    #[gpui::test]
    fn a_very_long_line_has_both_sides_wrapped(cx: &mut gpui::TestAppContext) {
        const WRAPS: &str = "EditorToggleUseSoftWraps";
        let folder = tempfile::tempdir().unwrap();
        jolt_settings::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        jolt_ui::advanced_settings::load([(jolt_ui::advanced_settings::FORCE_SOFT_WRAPS_OVER.id, "100")]);
        let side = |text: String| DiffSide::text(text, false, DiffTitle::default());
        let long = format!("{}\n", "x".repeat(101));
        let window = cx.add_window(|window, cx| {
            SimpleDiffViewer::new([side(long), side("short\n".into())], ChangeList::None, DiffPlace::Default, window, cx)
        });
        window
            .update(cx, |viewer, window, cx| {
                let wrapped = |viewer: &SimpleDiffViewer, cx: &App| {
                    let sides = [0, 1].map(|side| viewer.editors[side].read(cx).soft_wraps());
                    (sides, viewer.settings(cx).soft_wraps, viewer.shown_settings(cx).soft_wraps)
                };
                assert_eq!(wrapped(viewer, cx), ([true; 2], false, true));
                // Another option isn't saved with it.
                viewer.toggle_option("EditorToggleShowWhitespaces", window, cx);
                assert_eq!(wrapped(viewer, cx), ([true; 2], false, true));
                viewer.toggle_option(WRAPS, window, cx);
                assert_eq!(wrapped(viewer, cx), ([false; 2], false, false));
                viewer.toggle_option(WRAPS, window, cx);
                assert_eq!(wrapped(viewer, cx), ([true; 2], true, true));
            })
            .unwrap();
        jolt_ui::advanced_settings::load([]);
    }

    #[test]
    fn leaves_out_what_the_policies_say() {
        let (left, right) = ("a\nb  \nc d\nsame\n", "a\nb\nc  d\n\nsame\nnew\n");
        let changed = |ignore, highlight| {
            let changes = compare(left, right, Policies { ignore, highlight }).unwrap();
            changes.iter().map(|change| change.lines.clone()).collect::<Vec<_>>()
        };
        let by_word = HighlightPolicy::ByWord;
        assert_eq!(changed(IgnorePolicy::Default, by_word), [[1..3, 1..4], [4..4, 5..6]]);
        assert_eq!(changed(IgnorePolicy::TrimWhitespaces, by_word), [[2..3, 2..4], [4..4, 5..6]]);
        assert_eq!(changed(IgnorePolicy::IgnoreWhitespaces, by_word), [[3..3, 3..4], [4..4, 5..6]]);
        assert_eq!(changed(IgnorePolicy::IgnoreWhitespacesChunks, by_word), [[4..4, 5..6]]);
        assert!(changed(IgnorePolicy::Default, HighlightPolicy::DoNotHighlight).is_empty());
        // Within a line: words, characters, or nothing.
        let inner = |highlight| compare("one two\n", "one twx\n", Policies { highlight, ..Default::default() }).unwrap()[0].inner.clone();
        assert_eq!(inner(HighlightPolicy::ByWord), Some(vec![[4..7, 4..7]]));
        assert_eq!(inner(HighlightPolicy::ByChar), Some(vec![[6..7, 6..7]]));
        assert_eq!(inner(HighlightPolicy::ByLine), None);
    }

    #[test]
    fn compares_within_the_trackers_ranges() {
        let before = "fn main() {\n    helper();\n}\n\nfn helper() -> u32 {\n    42\n}\n";
        let after = "alpha one {\n  beta two {\n  }\n  epsilon {\n    zeta\n  }\n}\nplain line\nend\n";
        let Compared { changes, toggleable: ranges, .. } = compare_tracked(before, after, Policies::default()).unwrap();
        // The closing brace is in both, so that it splits the one range in two changes.
        assert_eq!(changes.iter().map(|change| change.lines.clone()).collect::<Vec<_>>(), [[0..6, 0..6], [7..7, 7..9]]);
        let ranges: Vec<_> = ranges.iter().map(|range| (range.lines.clone(), range.check_box, range.bar)).collect();
        assert_eq!(ranges, [([0..7, 0..9], 0, true)]);

        let (before, after) = ("a\nb\nc\nd\ne\n", "a\nB\nc\nd\ne\nf\n");
        let Compared { changes, toggleable: ranges, .. } = compare_tracked(before, after, Policies::default()).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(ranges.iter().map(|range| (range.check_box, range.bar)).collect::<Vec<_>>(), [(1, false), (5, false)]);
        // Without highlighting, the texts still differ.
        let off = Policies { highlight: HighlightPolicy::DoNotHighlight, ..Default::default() };
        let is_equal = |after| compare_tracked(before, after, off).map(|found| (found.changes.len(), found.equal));
        assert_eq!((is_equal(after), is_equal(before)), (Some((0, false)), Some((0, true))));
    }
}
