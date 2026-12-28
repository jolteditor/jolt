// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/actions/CompareClipboardWithSelectionAction.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/impl/DiffRequestProcessor.java
// - platform/diff-impl/src/com/intellij/diff/impl/CacheDiffRequestProcessor.java
// - platform/diff-impl/src/com/intellij/diff/actions/impl/DiffDifferenceNavigationAction.kt
// - platform/diff-impl/src/com/intellij/diff/actions/impl/DiffFileNavigationAction.kt
// - platform/diff-impl/src/com/intellij/diff/actions/impl/OpenInEditorAction.kt
// - platform/diff-impl/src/com/intellij/diff/actions/impl/FocusOppositePaneAction.java
// - platform/diff-impl/src/com/intellij/diff/contents/DocumentContentBase.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/DiffViewerBase.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (getStatusText, createMessagePanel)
// - platform/diff-impl/src/com/intellij/diff/impl/ui/DiffHeaderToolbarUtil.kt
// - platform/diff-impl/src/com/intellij/diff/impl/ui/DiffHeaderToolbarPanel.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupActions.kt (showDiff)

//! A comparison's panel (`DiffRequestProcessor`): the header with its toolbars and status, and
//! the side-by-side viewer under it.
mod menus;
mod settings_popup;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{Context, Entity, Pixels, SharedString, Subscription, Window, div, prelude::*, px};
use jolt_editor::Position;
use jolt_editor::document::FileFormat;
use jolt_settings::{DiffPlace, DiffSettings};
use jolt_ui::action_toolbar::{ActionToolbar, BUTTON_HEIGHT};
use jolt_ui::balloon;
use jolt_ui::copyable_label::CopyableLabel;
use jolt_ui::current_theme::editor;
use jolt_ui::editor_hint::EditorHint;
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::{ActionButton, ActiveTheme, PerformAction};

use crate::change_diff::{ChangeRequest, Revision};
use crate::diff_viewer::{ChangeList, Copying, DiffSide, DiffTitle, INCLUDE, INCLUDE_WHOLE, RevisionLabel, SimpleDiffViewer, Start};
use crate::partial_changes::PartialChanges;

/// Emitted to show another change of the comparison's chain (`Diff.PrevChange`, `Diff.NextChange`), from its first or last
/// difference when Next or Previous Difference goes there (`DiffRequestProcessor.runWithScrollPolicy`).
pub(super) struct GoToChange(pub usize, pub Option<Start>);

impl gpui::EventEmitter<GoToChange> for ClipboardDiff {}

/// Where a change's comparison sits in its chain, and what of it the header shows.
pub(super) struct ChainPlace {
    /// The shown change's index and the chain's length, none for one that can't go to other files (`isNavigationEnabled`).
    pub chain: Option<(usize, usize)>,
    /// The files counter's place and count (`change_diff::counter`), none for one that isn't in a chain of changes.
    pub counter: Option<(usize, usize)>,
    /// Each side's file, which Jump to Source opens.
    pub source_paths: [Option<PathBuf>; 2],
    /// The change's change list, if it is of one.
    pub change_list: ChangeList,
    /// What taking a side's text is called there (`ChangeRequest::accept_texts`).
    pub accept_texts: [Option<SharedString>; 2],
    /// Each side's file path as its title shows it (`DiffTitleWithDetailsCustomizers`).
    pub paths: [Option<String>; 2],
    /// What the titles have the revisions in.
    pub label: RevisionLabel,
    /// Each side's revision of its file, whose lines can be annotated.
    pub revisions: [Option<(Revision, PathBuf)>; 2],
    /// Whose settings it has.
    pub settings: DiffPlace,
}

impl ChainPlace {
    /// That of `request`, at `chain` of its files.
    pub(crate) fn of(request: &ChangeRequest, chain: Option<(usize, usize)>, counter: Option<(usize, usize)>, cx: &gpui::App) -> Self {
        Self {
            chain,
            counter,
            source_paths: request.source_paths(),
            change_list: request.change_list(),
            accept_texts: request.accept_texts(cx),
            paths: request.title_paths(),
            label: match (request.staging, &request.titles) {
                (true, _) => RevisionLabel::Plain,
                (_, Some(_)) => RevisionLabel::Copyable,
                (_, None) => RevisionLabel::Pane,
            },
            revisions: [request.before.clone(), request.after.clone()],
            settings: DiffPlace::Default,
        }
    }
}

/// Emitted to compare a side with the clipboard (`CompareClipboardWithSelectionAction` in its context menu).
pub(super) struct CompareWithClipboard(pub SideText);

impl gpui::EventEmitter<CompareWithClipboard> for ClipboardDiff {}

/// A text to compare with another, as one side shows it.
#[derive(Clone)]
pub(super) struct SideText {
    pub shown: DiffSide,
    /// The file it is the text of.
    pub path: Option<PathBuf>,
    /// The line that the comparison starts at.
    pub caret_line: usize,
}

/// Emitted to open a side's file (`Diff.OpenInEditor`).
#[derive(Clone)]
pub(super) struct JumpToSource {
    pub path: PathBuf,
    /// The place in the file, or in `text` if the side shows another one, which the file's present text is then compared with.
    pub place: Position,
    pub text: Option<String>,
}

impl gpui::EventEmitter<JumpToSource> for ClipboardDiff {}

/// What a side of a change's comparison shows.
pub(crate) enum SideContent {
    /// There is no file on this side.
    Missing,
    /// A revision's text, which can't be changed, and what it was written in.
    Text(String, Option<FileFormat>),
    /// The document of a file, which an editor shows; it can be changed.
    Document(Entity<jolt_editor::Editor>),
    /// The same for a file's text in git's index.
    Staged(Entity<jolt_editor::Editor>),
}

pub(super) struct ClipboardDiff {
    pub title: SharedString,
    /// The shown change's place in its chain and the chain's length (`DiffRequestChain`).
    chain: Option<(usize, usize)>,
    viewer: Entity<SimpleDiffViewer>,
    /// Each side's file, which Jump to Source opens (its content's navigatable), if it has one.
    source_paths: [Option<PathBuf>; 2],
    change_list: ChangeList,
    /// The files counter's place and count: the shown change's group in the chain.
    counter: Option<(usize, usize)>,
    /// Whether Next (true) or Previous Difference was pressed at the file's edge, so that the
    /// next press moves to that file (`DiffIterationState`).
    crossing: Option<bool>,
    /// Each side's revision of a file, if that is what it shows.
    revisions: [Option<(Revision, PathBuf)>; 2],
    /// Whether it is part of a dialog.
    in_dialog: bool,
    menu: ContextMenu,
    settings_popup: Option<jolt_ui::list_popup::PopupChain>,
    /// Where it is in its window.
    bounds: Rc<Cell<gpui::Bounds<gpui::Pixels>>>,
    /// Whether it is part of a tool window, whose contents all have its background.
    is_in_tool_window: bool,
    _subscriptions: [Subscription; 4],
}

impl ClipboardDiff {
    fn with_viewer(
        title: SharedString,
        sides: [DiffSide; 2],
        change_list: ChangeList,
        place: DiffPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let viewer = cx.new(|cx| SimpleDiffViewer::new(sides, change_list, place, window, cx));
        let [left, right] = Self::listen_for_menus(&viewer, cx);
        let open_line = cx.subscribe(&viewer, |this: &mut Self, viewer, event: &crate::diff_viewer::OpenLine, cx| {
            // Only a side with a file of its own opens it.
            if this.source_paths[event.side].is_some() {
                let place = viewer.read(cx).place_in_source(event.side, Position { line: event.line, column: 0 }, cx);
                this.open_source(place, cx);
            }
        });
        let subscriptions = [cx.observe(&viewer, |_, _, cx| cx.notify()), left, right, open_line];
        Self {
            title,
            chain: None,
            viewer,
            source_paths: [None, None],
            change_list,
            counter: None,
            crossing: None,
            revisions: [None, None],
            in_dialog: false,
            menu: ContextMenu::default(),
            settings_popup: None,
            bounds: Rc::default(),
            is_in_tool_window: false,
            _subscriptions: subscriptions,
        }
    }

    /// `CompareClipboardWithSelectionAction`: the clipboard's text, which can be changed, against
    /// the editor's document, or its selection.
    pub fn new(path: &Path, editor: &Entity<jolt_editor::Editor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (start, end) = editor.read(cx).selected_range();
        let selection = (start < end).then_some(start..end);
        let title = SideText::title(Some(path), selection.is_some(), cx);
        let shown = match selection {
            Some(part) => DiffSide::part_of(editor, part, title),
            None => DiffSide::document(editor, title),
        };
        let caret_line = editor.read(cx).caret().line;
        Self::with_clipboard(SideText { shown, path: Some(path.to_path_buf()), caret_line }, window, cx)
    }

    /// The same for the text of a side of another comparison.
    pub fn with_clipboard(side: SideText, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let SideText { shown: right, path, caret_line } = side;
        let text = |key: &str, args: &[&str]| ActionTexts::message("messages.DiffBundle", key, args, cx).unwrap_or_default();
        let clipboard = jolt_ui::clipboard::item(cx).and_then(|item| item.text()).unwrap_or_default();
        let left_title = DiffTitle { revision: text("diff.content.clipboard.content.title", &[]).to_string(), ..Default::default() };
        let left = DiffSide::text(clipboard, true, left_title);
        let title = match path.as_deref().and_then(Path::file_name) {
            Some(name) => text("diff.clipboard.vs.editor.dialog.title.with.filename", &[&name.to_string_lossy()]),
            None => text("diff.clipboard.vs.editor.dialog.title", &[]),
        };
        let is_whole_file = right.source.is_some() && right.part.is_none();
        let mut diff = Self::with_viewer(title, [left, right], ChangeList::None, DiffPlace::Default, window, cx);
        if let Some(path) = path {
            diff.viewer.update(cx, |viewer, cx| viewer.set_language(&path, cx));
            diff.source_paths[1] = Some(path.clone()).filter(|path| path.is_file());
            diff.revisions[1] = is_whole_file.then_some((Revision::Local, path));
        }
        diff.viewer.update(cx, |viewer, _| viewer.start_at(Start::Line(1, caret_line)));
        diff
    }

    /// Two open files, each side following its editor.
    pub fn files(
        path: &std::path::Path,
        editor: &Entity<jolt_editor::Editor>,
        other: &std::path::Path,
        source: &Entity<jolt_editor::Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = |path: &std::path::Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let left = DiffSide::document(source, DiffTitle { revision: other.display().to_string(), ..Default::default() });
        let right_title = format!("{} ({})", name(path), path.parent().unwrap_or(path).display());
        let right = DiffSide::document(editor, DiffTitle { revision: right_title, ..Default::default() });
        let title = format!("{} vs {}", name(other), name(path));
        let mut diff = Self::with_viewer(title.into(), [left, right], ChangeList::None, DiffPlace::Default, window, cx);
        diff.source_paths = [other, path].map(|path| Some(path.to_path_buf()));
        diff.revisions = [other, path].map(|path| Some((Revision::Local, path.to_path_buf())));
        diff
    }

    /// A `SimpleDiffRequest` of `left` and the document `editor` shows, in a panel of its own
    /// (`DiffRequestPanel`): nothing to step to, and no source to jump to.
    pub fn request(
        title: String,
        [left_title, right_title]: [String; 2],
        left: String,
        editor: &Entity<jolt_editor::Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let left = DiffSide::text(left, false, DiffTitle { revision: left_title, ..Default::default() });
        let right = DiffSide::document(editor, DiffTitle { revision: right_title, ..Default::default() });
        Self { in_dialog: true, ..Self::with_viewer(title.into(), [left, right], ChangeList::None, DiffPlace::Default, window, cx) }
    }

    /// `LineStatusMarkerPopupActions.showDiff`: the lines of a change, and one more at each end, in the last commit's text
    /// `base` and in the document `editor` shows.
    pub fn range(
        path: &std::path::Path,
        base: &str,
        editor: &Entity<jolt_editor::Editor>,
        range: jolt_editor::line_status::LineStatusRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = |key: &str| ActionTexts::message("messages.DiffBundle", key, &[], cx).unwrap_or_default();
        let title = text("dialog.title.diff.for.range");
        let titles = ["diff.content.title.up.to.date", "diff.content.title.current.range"]
            .map(|key| DiffTitle { revision: text(key).to_string(), ..Default::default() });
        let [left_title, right_title] = titles;
        let document = editor.read(cx).document().clone();
        let range = range.expanded(document.line_count(), base.split('\n').count());
        let left = DiffSide::lines(base, range.vcs_line1..range.vcs_line2, left_title);
        let part = crate::diff_viewer::lines_range(&document, range.line1..range.line2);
        let right = DiffSide::part_of(editor, part, right_title);
        let mut diff = Self::with_viewer(title, [left, right], ChangeList::None, DiffPlace::Default, window, cx);
        diff.source_paths[1] = Some(path.to_path_buf());
        diff
    }

    /// A change's revisions (`ChangeDiffRequestProducer.createRequest`): `title` and each side's
    /// title and content.
    pub fn change(
        title: String,
        [left_title, right_title]: [String; 2],
        [left, right]: [SideContent; 2],
        place: ChainPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ChainPlace { chain, counter, source_paths, change_list, accept_texts, paths, label, revisions, settings } = place;
        let [left_path, right_path] = paths;
        let has_document = [&left, &right].iter().any(|content| matches!(content, SideContent::Document(_) | SideContent::Staged(_)));
        let side = |content: SideContent, title: DiffTitle| match content {
            SideContent::Missing => DiffSide::missing(title),
            SideContent::Text(text, format) => DiffSide::text(text, false, DiffTitle { format, ..title }),
            SideContent::Document(editor) => DiffSide::document(&editor, title),
            // Not a file of the project (`GitIndexVirtualFile`).
            SideContent::Staged(editor) => DiffSide { inspected: jolt_editor::Inspected::Partly, ..DiffSide::document(&editor, title) },
        };
        // `DiffEditorTitleDetails.getFilePathLabel`.
        let full = |side: usize| revisions[side].as_ref().map(|(_, path)| crate::search_everywhere::user_home_relative(path));
        let left = side(left, DiffTitle { revision: left_title, path: left_path, full_path: full(0), label, format: None });
        let right = side(right, DiffTitle { revision: right_title, path: right_path, full_path: full(1), label, format: None });
        let mut diff = Self::with_viewer(crate::change_diff::tab_title(&title).into(), [left, right], change_list, settings, window, cx);
        diff.chain = chain;
        diff.counter = counter;
        diff.viewer.update(cx, |viewer, _| viewer.set_accept_texts(accept_texts));
        if let Some(path) = source_paths[1].as_ref().filter(|_| !has_document) {
            diff.viewer.update(cx, |viewer, cx| viewer.set_language(path, cx));
        }
        diff.source_paths = source_paths;
        for (side, revision) in revisions.iter().enumerate().filter(|_| label == RevisionLabel::Pane) {
            let Some((Revision::Commit(hash), path)) = revision else { continue };
            let text = crate::revision_tooltips::read(hash, path.clone(), cx);
            cx.spawn(async move |this, cx| {
                let Some(text) = text.await else { return };
                this.update(cx, |this, cx| this.viewer.update(cx, |viewer, _| viewer.set_revision_tooltip(side, text))).ok();
            })
            .detach();
        }
        diff.revisions = revisions;
        diff
    }

    /// Its place among the changes it moves between, the files counter's, and whether the commit includes the change.
    pub(crate) fn set_place(&mut self, chain: (usize, usize), counter: (usize, usize), change_list: ChangeList, cx: &mut Context<Self>) {
        (self.chain, self.counter, self.change_list) = (Some(chain), Some(counter), change_list);
        self.viewer.update(cx, |viewer, cx| viewer.set_change_list(change_list, cx));
        cx.notify();
    }

    /// Has the commit take of the shown file's changes what `changes` says, where the commit can leave some out.
    pub(crate) fn track(&self, request: &ChangeRequest, changes: &Entity<PartialChanges>, cx: &mut Context<Self>) {
        if let (ChangeList::Commit(_), Some(path)) = (self.change_list, request.local_path()) {
            self.viewer.update(cx, |viewer, cx| viewer.track(changes, path, cx));
        }
    }

    /// The revisions its sides show whole.
    pub(crate) fn revisions(&self) -> &[Option<(Revision, PathBuf)>; 2] {
        &self.revisions
    }

    pub(crate) fn viewer(&self) -> &Entity<SimpleDiffViewer> {
        &self.viewer
    }

    /// Gives the current side's editor the focus (`DiffRequestProcessor.getPreferredFocusedComponent`).
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = gpui::Focusable::focus_handle(self.viewer.read(cx).current_editor(), cx);
        window.focus(&focus, cx);
    }

    /// The side of the editor last focused (`TwosideTextDiffViewer.getCurrentSide`).
    pub(crate) fn current_side(&self, cx: &gpui::App) -> usize {
        self.viewer.read(cx).current_side()
    }

    /// `PrevNextDifferenceIterableBase.canGoNext`/`canGoPrev` by the current editor's caret.
    fn can_step_in_file(&self, next: bool, cx: &gpui::App) -> bool {
        self.viewer.read(cx).can_step(next, cx)
    }

    /// The place of the chain's previous or next file (`PREV_NEXT_FILE_ITERABLE`).
    fn next_file(&self, next: bool) -> Option<usize> {
        let (index, count) = self.chain?;
        if next { Some(index + 1).filter(|index| *index < count) } else { index.checked_sub(1) }
    }

    /// Whether Previous and Next Difference go on to other files (`isGoToNextFileOnNextDifference`).
    fn crosses_files(&self, cx: &gpui::App) -> bool {
        self.chain.is_some() && DiffSettings::get(cx).go_to_next_file
    }

    fn can_step_file(&self, next: bool, cx: &gpui::App) -> bool {
        self.crosses_files(cx) && self.next_file(next).is_some()
    }

    /// `DiffDifferenceNavigationAction.isAvailable`: a file with one side has no differences to go to.
    fn has_differences(&self, cx: &gpui::App) -> bool {
        !self.viewer.read(cx).is_one_sided() || self.crosses_files(cx)
    }

    /// `DiffDifferenceNavigationAction.update`.
    fn can_step(&self, next: bool, cx: &gpui::App) -> bool {
        self.can_step_in_file(next, cx) || self.can_step_file(next, cx)
    }

    /// `DiffDifferenceNavigationAction.actionPerformed`: to the next or previous change; past the
    /// last one, the first press only arms the move to the next file (`prepareGoNext`) and the
    /// second makes it.
    fn step(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.can_step_in_file(next, cx) {
            self.viewer.update(cx, |viewer, cx| viewer.step(next, cx));
            self.crossing = None;
            cx.notify();
            return;
        }
        let Some(index) = self.next_file(next).filter(|_| self.crosses_files(cx)) else { return };
        if self.crossing == Some(next) {
            self.crossing = None;
            cx.emit(GoToChange(index, Some(if next { Start::FirstChange } else { Start::LastChange })));
        } else {
            self.crossing = Some(next);
            let hint = press_again_hint(next, cx);
            self.viewer.update(cx, |viewer, cx| viewer.show_hint_at_change(hint, next, cx));
        }
    }
}

/// The key context of a comparison (`DiffRequestProcessor`'s main panel).
pub(crate) const KEY_CONTEXT: &str = "DiffPanel";
/// The actions whose shortcuts work there: the toolbar's, and the viewer's own.
pub(crate) const ACTIONS: [&str; 16] = [
    "PreviousDiff",
    "NextDiff",
    "Diff.PrevChange",
    "Diff.NextChange",
    "EditSource",
    "Diff.FocusOppositePane",
    "Diff.FocusOppositePaneAndScroll",
    "Diff.ApplyLeftSide",
    "Diff.AppendLeftSide",
    "Diff.ApplyRightSide",
    "Diff.AppendRightSide",
    "Diff.ShowSettingsPopup",
    "GotoLine",
    INCLUDE[0].0,
    INCLUDE[1].0,
    INCLUDE_WHOLE,
];

impl ClipboardDiff {
    /// Performs one of [`ACTIONS`], and whether it is there: one that has nothing to do keeps its shortcut from others
    /// (`ActionPromoter.suppress`).
    fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "PreviousDiff" | "NextDiff" => {
                if !self.has_differences(cx) {
                    return false;
                }
                self.step(id == "NextDiff", cx);
            }
            "Diff.PrevChange" | "Diff.NextChange" => {
                if self.chain.is_none() {
                    return false;
                }
                if let Some(index) = self.next_file(id == "Diff.NextChange") {
                    cx.emit(GoToChange(index, None));
                }
            }
            "EditSource" => self.jump_to_source(cx),
            "GotoLine" => {
                let editor = self.viewer.read(cx).current_editor().clone();
                crate::goto_line_dialog::show(&editor, window, cx);
            }
            "Diff.ShowSettingsPopup" => {
                let diff = cx.weak_entity();
                window.defer(cx, move |window, cx| Self::show_actions(&diff, window, cx));
            }
            _ if self.viewer.read(cx).is_one_sided() => return false,
            "Diff.FocusOppositePane" | "Diff.FocusOppositePaneAndScroll" => {
                let takes_caret = id == "Diff.FocusOppositePaneAndScroll";
                self.viewer.update(cx, |viewer, cx| viewer.focus_opposite(takes_caret, window, cx));
            }
            INCLUDE_WHOLE => {
                if self.change_list.included().is_none() {
                    return false;
                }
                self.viewer.update(cx, |viewer, cx| viewer.toggle_selected(viewer.current_side(), cx));
            }
            _ => {
                if let Some((_, includes)) = INCLUDE.into_iter().find(|(include, _)| *include == id) {
                    if self.change_list.included().is_none() {
                        return false;
                    }
                    self.viewer.update(cx, |viewer, cx| viewer.include_selected(viewer.current_side(), includes, cx));
                    return true;
                }
                let Some(copying) = Copying::of_action(id) else { return false };
                self.viewer.update(cx, |viewer, cx| viewer.copy_selected(copying, window, cx));
            }
        }
        true
    }

    /// `OpenInEditorAction`.
    fn jump_to_source(&self, cx: &mut Context<Self>) {
        let place = self.viewer.read(cx).source_place(self.source_paths.each_ref().map(Option::is_some), cx);
        if let Some(place) = place {
            self.open_source(place, cx);
        }
    }

    fn open_source(&self, (side, place, text): (usize, Position, Option<String>), cx: &mut Context<Self>) {
        if let Some(path) = self.source_paths[side].clone() {
            cx.emit(JumpToSource { path, place, text });
        }
    }
}

/// The hint that another press goes to the next or the previous file (`DiffRequestProcessor.notifyMessage`), below the change
/// or above it.
fn press_again_hint(next: bool, cx: &gpui::App) -> EditorHint {
    let text = |key: &str, args: &[&str]| {
        // A backslash keeps a "&" from marking a mnemonic.
        ActionTexts::message("messages.DiffBundle", key, args, cx).unwrap_or_default().replace("\\&", "&")
    };
    let (key, position) = match next {
        true => ("press.again.to.go.to.the.next.file", balloon::Position::Below),
        false => ("press.again.to.go.to.the.previous.file", balloon::Position::Above),
    };
    // `DiffUtil.getSettingsConfigurablePath`.
    let path = text(if cfg!(target_os = "macos") { "label.diff.settings.path.macos" } else { "label.diff.settings.path" }, &[]);
    EditorHint::new(text(key, &[]), position).plain().remark(text("notification.you.can.disable.this.feature.in.0", &[&path]))
}

/// `DiffHeaderToolbarUtil.createLayoutPanel`'s gap between cells (`horizontalDefaultGap`).
const HEADER_GAP: f32 = 10.;
/// `DiffToolbarIslandPanelUI`: its border's insets (top, sides), the island's fixed height, and
/// its corners' radius (`ARC_RADIUS`).
const ISLAND_INSETS: (f32, f32) = (2., 6.);
const ISLAND_HEIGHT: f32 = 40.;
const ISLAND_ARC_RADIUS: f32 = 6.;
/// `StatusPanel`: its border `empty(0, 2)` and its label's `GridBag` insets `(0, 2)`.
const STATUS_INSET: f32 = 2. + 2.;

impl ClipboardDiff {
    pub(crate) fn set_in_tool_window(&mut self) {
        self.is_in_tool_window = true;
    }

    /// `SimpleDiffViewer.getStatusTextMessage`: `DiffUtil.getStatusText`, or for a local change
    /// with commit inclusion `LocalTrackerDiffUtil.getStatusText`, which adds how many are
    /// included when not all are. A file with one side has none (`SimpleOnesideDiffViewer`).
    fn status_text(&self, cx: &gpui::App) -> Option<String> {
        if self.viewer.read(cx).is_one_sided() {
            return None;
        }
        let viewer = self.viewer.read(cx);
        let text = |key: &str| ActionTexts::message("messages.DiffBundle", key, &[], cx).map(|text| text.to_string());
        // The change list's says "Differences ignored" for that too.
        if viewer.highlight_policy() == jolt_settings::HighlightPolicy::DoNotHighlight && self.change_list.included().is_none() {
            return text("diff.highlighting.disabled.text");
        }
        let (total, included) = viewer.count()?;
        if viewer.ignores_all() {
            return text("diff.all.differences.ignored.text");
        }
        let count = total.to_string();
        let message = |key: &str, arg: &str| {
            jolt_ui::popup_menu::ActionTexts::message("messages.DiffBundle", key, &[arg], cx)
                .map(|text| text.to_string())
                .unwrap_or_default()
        };
        let mut text = message("diff.count.differences.status.text", &count);
        if self.change_list.included().is_some() && included != total {
            text += &message("diff.included.count.differences.status.text", &included.to_string());
        }
        Some(text)
    }

    /// The header (`DiffHeaderToolbarPanel`): in Islands themes an island (`DiffToolbarIslandPanelUI`),
    /// otherwise a plain panel; inside it one row (`DiffHeaderToolbarUtil.createLayoutPanel`) of the
    /// toolbar at the left, then at the right the status, the tool chooser and the right toolbar,
    /// `HEADER_GAP` apart between their visual bounds.
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        use jolt_ui::help_tooltip::HelpTooltip;
        use jolt_ui::segmented_button::{Segment, SegmentedButton};
        let text = |key: &str| jolt_ui::popup_menu::ActionTexts::message("messages.DiffBundle", key, &[], cx).unwrap_or_default();

        // `DiffRequestProcessor.getNavigationActions`, then the viewer's actions.
        let mut toolbar = ActionToolbar::new("diff-nav");
        if self.has_differences(cx) {
            let step =
                |next: bool| step_button(next, self.can_step(next, cx)).on_click(cx.listener(move |this, _, _, cx| this.step(next, cx)));
            toolbar = toolbar.button(step(false)).button(step(true)).separator();
        }
        let has_source = self.source_paths.iter().any(Option::is_some);
        toolbar = toolbar.button(jump_button(has_source).on_click(cx.listener(|this, _, _, cx| this.jump_to_source(cx)))).separator();
        // Compare Previous File and Compare Next File, which a chain with one file hasn't unless it can get others, and between
        // them the Go to Changed File link, which every chain of changes has.
        let go = |next: bool| {
            let index = self.next_file(next);
            file_button(next, index.is_some())
                .on_click(cx.listener(move |_, _, _, cx| index.into_iter().for_each(|index| cx.emit(GoToChange(index, None)))))
        };
        if self.chain.is_some() {
            toolbar = toolbar.button(go(false));
        }
        if let Some((position, files)) = self.counter {
            toolbar = with_files_counter(toolbar, position, files, window, cx);
        }
        if self.chain.is_some() {
            toolbar = toolbar.button(go(true));
        }
        if self.counter.is_some() || self.chain.is_some() {
            toolbar = toolbar.separator();
        }
        // `SimpleDiffViewer.createToolbarActions`: `ToggleExpandByDefaultAction`.
        let settings = self.viewer.read(cx).settings(cx);
        if settings.context_range.is_some() {
            let collapse = jolt_icons::action_icon("AllIcons.Actions.Collapseall").unwrap_or("expui/general/collapseAll.svg");
            let pressed = jolt_ui::current_theme::action_button::pressed_background(cx.theme());
            toolbar = toolbar.button(
                ActionButton::new("collapse-unchanged", collapse)
                    .selected(!settings.expand_by_default, pressed, None)
                    .help(HelpTooltip::new(text("collapse.unchanged.fragments")))
                    .on_click(cx.listener(|this, _, window, cx| this.choose_setting(menus::COLLAPSE_UNCHANGED, window, cx))),
            );
        }
        // The right toolbar: the editor settings group (`SetEditorSettingsActionGroup`), a popup
        // group, so its button carries the drop-down mark.
        let gear = jolt_icons::action_icon("AllIcons.General.GearPlain").unwrap_or("expui/general/settings.svg");
        let diff = cx.weak_entity();
        let right_toolbar = ActionToolbar::new("diff-settings").button(
            ActionButton::new("diff-settings", gear)
                .dropdown(true)
                .help(HelpTooltip::new(text("editor.settings")))
                .on_click_bounds(move |bounds, window, cx| Self::show_settings(&diff, bounds, window, cx)),
        );

        // The tool chooser (`DiffToolChooser.createComponent`): the side-by-side viewer, and the
        // unified one, which isn't ported.
        let segments = vec![
            Segment::icon("expui/diff/sideBySide.svg").help(HelpTooltip::new(text("side.by.side.viewer"))),
            Segment::icon("expui/diff/unified.svg").help(HelpTooltip::new(text("unified.viewer"))).unported(),
        ];
        let chooser = SegmentedButton::new("diff-tool-chooser", segments, Some(0)).unfocusable();
        let status = self.status_text(cx);
        header_panel(toolbar, status, Some(chooser), Some(right_toolbar), self.is_in_tool_window, window, cx)
    }
}

/// What a comparison shows instead of texts (`DiffUtil.createMessagePanel`): a label that can be copied, in the middle, colored as
/// the scheme's comments.
pub(crate) fn message_panel(message: &'static str, cx: &gpui::App) -> impl IntoElement + use<> {
    const BORDER: f32 = 5.;
    let theme = cx.theme();
    let comments = theme.scheme_attributes("DEFAULT_LINE_COMMENT").filter(|comments| comments.background.is_none());
    let color = comments.and_then(|comments| comments.foreground).map(jolt_ui::hsla).unwrap_or_else(|| editor::foreground(theme));
    let label = move |room: gpui::Size<Pixels>, window: &mut Window, cx: &mut gpui::App| {
        // `SingleComponentCenteringLayout`.
        let size = CopyableLabel::preferred_size(message, window, cx);
        let start = |room: Pixels, length: Pixels| px(BORDER + ((f32::from(room - length) - 2. * BORDER) / 2.).trunc().max(0.));
        let label = CopyableLabel::new("diff-message", message).color(color);
        let place = div().absolute().left(start(room.width, size.width)).top(start(room.height, size.height));
        place.w(size.width).h(size.height).child(label)
    };
    div().flex_1().min_h_0().relative().child(jolt_ui::size_aware(label))
}

/// The header of a comparison that has nothing to show (`NoDiffRequest`), in a tool window; `goes_to_files` if it can get several.
pub(crate) fn empty_header(goes_to_files: bool, window: &mut Window, cx: &mut gpui::App) -> gpui::AnyElement {
    let mut toolbar = ActionToolbar::new("diff-nav");
    if goes_to_files && DiffSettings::get(cx).go_to_next_file {
        toolbar = toolbar.button(step_button(false, false)).button(step_button(true, false)).separator();
    }
    toolbar = toolbar.button(jump_button(false));
    if goes_to_files {
        toolbar = with_files_counter(toolbar.separator().button(file_button(false, false)), 0, 0, window, cx);
        toolbar = toolbar.button(file_button(true, false));
    }
    header_panel(toolbar, None, None, None, true, window, cx)
}

/// `DiffPreviousDifferenceAction` or `DiffNextDifferenceAction`.
fn step_button(next: bool, enabled: bool) -> ActionButton {
    let button = match next {
        false => ActionButton::new("previous", "expui/general/up.svg").action("PreviousDiff", None),
        true => ActionButton::new("next", "expui/general/down.svg").action("NextDiff", None),
    };
    button.disabled(!enabled)
}

/// `OpenInEditorAction`: the text, icon and shortcut of Jump to Source (`EditSource`); shown but disabled with nothing to navigate to.
fn jump_button(enabled: bool) -> ActionButton {
    let icon = jolt_icons::action_icon("AllIcons.Actions.EditSource").unwrap_or("expui/general/edit.svg");
    ActionButton::new("open-in-editor", icon).action("EditSource", None).disabled(!enabled)
}

/// `DiffPreviousFileAction` or `DiffNextFileAction`.
fn file_button(next: bool, enabled: bool) -> ActionButton {
    let button = match next {
        false => {
            let icon = jolt_icons::action_icon("AllIcons.Actions.Back").unwrap_or("expui/general/left.svg");
            ActionButton::new("previous-file", icon).action("Diff.PrevChange", None)
        }
        true => {
            let icon = jolt_icons::action_icon("AllIcons.Actions.Forward").unwrap_or("expui/general/right.svg");
            ActionButton::new("next-file", icon).action("Diff.NextChange", None)
        }
    };
    button.disabled(!enabled)
}

/// Adds the Go to Changed File link (`PresentableGoToChangePopupAction`), which counts the change's group of `files` and is enabled
/// when it holds several; its popup isn't ported.
fn with_files_counter(toolbar: ActionToolbar, position: usize, files: usize, window: &Window, cx: &gpui::App) -> ActionToolbar {
    let theme = cx.theme();
    let ui_size = theme.ui_font_size;
    // DiffBundle `diff.files.count.progress` (`DiffFilesCounterState.text`).
    let args = [&*files.to_string(), &(position + 1).to_string()];
    let counter: SharedString = ActionTexts::message("messages.DiffBundle", "diff.files.count.progress", &args, cx).unwrap_or_default();
    // `AnActionLink` (`DefaultLinkButtonUI`): the label font, a pixel of focus insets each side, `Link.activeForeground` or
    // `Link.disabledForeground`.
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let width = f32::from(jolt_ui::text_metrics::java_string_width(&counter, &font, ui_size, window)) + 2.;
    let enabled = files > 1;
    let color = if enabled {
        theme.color_or("Link.activeForeground", 0x548AF7)
    } else {
        theme.color_chain(&["Link.disabledForeground", "Label.disabledForeground"], 0x6F737A)
    };
    // The toolbar centers the link, whose text has a pixel around it, by whole pixels.
    let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, ui_size, gpui::FontWeight::NORMAL, cx);
    let top = (BUTTON_HEIGHT as i32 - (metrics.height + 2)) / 2 + 1;
    let (text_top, line_height) = (metrics.top_for_baseline(top + metrics.ascent), metrics.line_height());
    toolbar.custom(width, move |_, _| {
        let text = div().absolute().top(text_top).left(px(1.)).line_height(line_height).whitespace_nowrap();
        let link = div().relative().h(px(BUTTON_HEIGHT)).text_color(color).child(text.child(counter.clone()));
        if enabled { jolt_ui::unported::Unported::unported(link) } else { link }.into_any_element()
    })
}

/// A comparison's header (`DiffHeaderToolbarUtil.createHeaderPanel`): the toolbar, and what is at its right end.
fn header_panel(
    toolbar: ActionToolbar,
    status: Option<String>,
    chooser: Option<jolt_ui::segmented_button::SegmentedButton>,
    right_toolbar: Option<ActionToolbar>,
    is_in_tool_window: bool,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    use jolt_ui::segmented_button::SegmentedButton;
    let (chooser_width, chooser_height) = chooser.as_ref().map_or((0., 0.), |chooser| chooser.preferred_size(window, cx));
    let theme = cx.theme();
    let insets = jolt_ui::action_toolbar::insets(theme);
    let islands = theme.defaults().string("Diff.HeaderToolbarPanelUI").is_some_and(|ui| ui.ends_with("DiffToolbarIslandPanelUI"));
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let ui_size = theme.ui_font_size;
    let toolbar_widths = (toolbar.minimum_width(theme), toolbar.preferred_width(theme));
    let right_width = right_toolbar.as_ref().map_or(0., |toolbar| toolbar.preferred_width(theme));
    let chooser_padding = SegmentedButton::VISUAL_PADDING;

    let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, ui_size, gpui::FontWeight::NORMAL, cx);
    let status_height = metrics.height as f32;
    let status_width = status
        .as_ref()
        .map_or(0., |text| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, ui_size, window)) + 2. * STATUS_INSET);

    // The row's cells as (visual height, top padding): the toolbars' insets and the chooser's
    // `VISUAL_PADDINGS` are left out of their visual bounds. The grid's outside gaps
    // (`GridImpl.calculateOutsideGaps`, then `getOutsideGaps` with the panel's insets
    // `empty(0, 1)`) are how far the cells reach past the row, centered in its preferred height.
    let toolbar_visual = BUTTON_HEIGHT;
    let chooser_visual = chooser_height - 2. * chooser_padding;
    let row_preferred = toolbar_visual.max(chooser_visual).max(status_height);
    let centered = |visual: f32, row: f32| ((row - visual) / 2.).floor();
    let outside_top = (insets.top - centered(toolbar_visual, row_preferred))
        .max(chooser_padding - centered(chooser_visual, row_preferred))
        .max(-centered(status_height, row_preferred))
        .max(0.);
    let outside_x = insets.left.max(chooser_padding).max(1.);
    let panel_height = if islands { ISLAND_HEIGHT } else { row_preferred + 2. * outside_top };
    let (panel_top, panel_side) = if islands { ISLAND_INSETS } else { (0., 0.) };
    // The row takes the panel's height (`resizableRow`); each cell is centered in it.
    let row_height = panel_height - 2. * outside_top;
    let top = |visual: f32, padding: f32| panel_top + outside_top + centered(visual, row_height) - padding;

    let island = islands.then(|| {
        // `ToolWindowImpl.updateContentBackgroundColors` sets it for all that a tool window holds.
        let fill = match is_in_tool_window {
            true => jolt_ui::current_theme::tool_window::background(theme),
            false => theme.color_or("Editor.SearchField.background", 0x2B2D30),
        };
        let border = theme.color_or("Editor.SearchField.borderColor", 0x393B40);
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                use jolt_ui::java2d::{fill_even_odd, round_rectangle};
                // `RectanglePainter2D.FILL` and `DRAW` with a centered 1 pixel stroke: the
                // fill's arc two wider, the outline's one wider outside and two narrower in.
                let x = f32::from(bounds.origin.x) + panel_side;
                let y = f32::from(bounds.origin.y) + panel_top;
                let (w, h) = (f32::from(bounds.size.width) - 2. * panel_side, panel_height);
                let arc = ISLAND_ARC_RADIUS * 2.;
                fill_even_odd(&round_rectangle(x, y, w, h, arc + 2., arc + 2.), fill, bounds, window, cx);
                let mut outline = round_rectangle(x, y, w, h, arc + 1., arc + 1.);
                outline.extend(round_rectangle(x + 1., y + 1., w - 2., h - 2., arc - 2., arc - 2.));
                fill_even_odd(&outline, border, bounds, window, cx);
            },
        )
        .absolute()
        .size_full()
    });
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(panel_top + panel_height))
        .when(!islands, |d| d.bg(theme.color_or("Panel.background", 0x2B2D30)))
        .children(island)
        .child(
            // Each `HEADER_GAP` from the next one's visual bounds. What there is no room for ends up past the right edge.
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(panel_side))
                .right(px(panel_side))
                .pl(px(outside_x - insets.left))
                .pr(px(outside_x - insets.right))
                .flex()
                .items_start()
                .overflow_hidden()
                .child(
                    // Its preferred width while there's room; less hides its last actions behind the expand icon
                    // (`AutoLayoutStrategy`), which stays (`KotlinUiDslServiceImpl` has the grid respect minimum sizes).
                    div()
                        .flex_1()
                        .min_w(px(toolbar_widths.0))
                        .mt(px(top(toolbar_visual, insets.top)))
                        .child(div().max_w(px(toolbar_widths.1)).overflow_hidden().child(toolbar)),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(px(HEADER_GAP - insets.right))
                        .mt(px(top(status_height, 0.)))
                        .w(px(status_width))
                        .h(px(status_height))
                        .px(px(if status.is_some() { STATUS_INSET } else { 0. }))
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
                        .children(status),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(px(HEADER_GAP - chooser_padding))
                        .mt(px(top(chooser_visual, chooser_padding)))
                        .w(px(chooser_width))
                        .children(chooser),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(px(HEADER_GAP - chooser_padding - insets.left))
                        .mt(px(top(toolbar_visual, insets.top)))
                        .w(px(right_width))
                        .children(right_toolbar),
                ),
        )
        .into_any_element()
}

impl Render for ClipboardDiff {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(window, cx);
        let background = jolt_ui::current_theme::editor::background(cx.theme());
        let bounds = self.bounds.clone();
        div()
            .key_context(KEY_CONTEXT)
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .capture_action(cx.listener(|this, action: &PerformAction, _, cx| {
                if matches!(&*action.id, "$Undo" | "$Redo")
                    && this.viewer.update(cx, |viewer, cx| viewer.undo_on_other_side(action.id == "$Redo", cx))
                {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                if !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .child(header)
            .child(div().flex_1().min_h_0().child(self.viewer.clone()))
            .children(self.menu.render(window))
            .child(gpui::canvas(move |shown, _, _| bounds.set(shown), |_, _, _, _| ()).absolute().size_full())
    }
}
