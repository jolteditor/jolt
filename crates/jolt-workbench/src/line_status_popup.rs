// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupPanel.java
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupActions.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupService.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerMarkerRenderer.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusTracker.kt (createToolbarActions)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/RollbackLineStatusAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/PartialLocalLineStatusTracker.kt (MyLineStatusMarkerRenderer)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/commit/CommitChunkComponent.kt
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (MyLineStatusMarkerPopupRenderer)
// - platform/vcs-impl/src/com/intellij/vcs/commit/AmendCommitHandlerImpl.kt

//! A VCS marker's popup (`LineStatusMarkerPopupPanel`): a toolbar with the previous and next
//! change, rollback, the diff and copy, over the base's lines of the range. With changelists
//! (`ChangelistsLocalLineStatusTracker`), the toolbar adds the changelists group, and a field
//! beside it commits the range alone (`CommitChunkPanel`).

mod staging;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Task, WeakEntity, Window, div, px,
};
use jolt_diff::{ComparisonPolicy, DiffFragment, Utf16Text};
use jolt_editor::line_status::LineStatusRange;
use jolt_editor::markup::RangeHighlighter;
use jolt_editor::{Document, Editor, Excerpt};
use jolt_protocol::GitCommitted;
use jolt_settings::vcs_configuration;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::{ActionButton, ActiveTheme as _};
use jolt_util::machine_path::MachinePathBuf;

use crate::amend_commit::AmendData;
use crate::commit_input_border;
use crate::commit_message::{self, CommitMessage};
use crate::diff_viewer::DiffType;
use crate::message_history::{self, FieldBounds};
use crate::workers;
pub(crate) use staging::Staging;

/// `LineStatusMarkerPopupPanel`'s toolbar border: `JBUI.Borders.empty(3, 0)` around the toolbar,
/// then `VersionControl.MarkerPopup.borderInsets`, `JBUI.insets(3, 8, 3, 10)` in the New UI.
const TOOLBAR_PADDING_Y: f32 = 3.;
const BORDER_INSETS: (f32, f32, f32, f32) = (3., 8., 3., 10.);
/// `createEditorFragmentBorder`: a one-pixel line, then two pixels empty.
const FRAGMENT_INSET: f32 = 2.;
/// `getPreferredSize`: the least gap to the window's edges, and the room for a scroll bar.
const WINDOW_GAP: f32 = 10.;
const HORIZONTAL_SCROLLBAR: f32 = 20.;

/// `createEditorPane`'s label: the gap under it.
const LABEL_GAP: f32 = 2.;

/// Lines without the last one's break (`DiffUtil.getLinesContent`).
fn content(lines: &str) -> &str {
    lines.strip_suffix('\n').unwrap_or(lines)
}

fn lines_of(text: &str, lines: Range<usize>) -> Vec<String> {
    text.split_inclusive('\n').skip(lines.start).take(lines.len()).map(str::to_owned).collect()
}

fn kind_of(word: &DiffFragment) -> DiffType {
    DiffType::of(word.start_offset1 == word.end_offset1, word.start_offset2 == word.end_offset2)
}

/// What the popup's buttons and links do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopupAction {
    Previous,
    Next,
    Rollback,
    ShowDiff,
    Copy,
    Stage,
    Unstage,
}

/// Old lines in the popup, in an editor.
struct Fragment {
    /// What they are, where the popup has two (`createEditorPane`).
    label: Option<SharedString>,
    text: String,
    editor: Entity<Editor>,
    /// The size that shows all of them, with the label.
    size: (f32, f32),
}

/// `CommitChunkPanel`'s `Spec`: the gap before the field, its width before and after it takes
/// the focus, its greatest height, and the message length past which the actions go under it.
const COMMIT_LEFT_GAP: f32 = 12.;
const COMMIT_DEFAULT_WIDTH: i32 = 255;
const COMMIT_MAX_WIDTH: i32 = 660;
const COMMIT_MAX_HEIGHT: f32 = 100.;
const INLINED_ACTIONS_TEXT_LIMIT: usize = 50;
/// `Spec.Animation`: 20 frames over 150 ms.
const COMMIT_ANIMATION: jolt_ui::animator::Animator = jolt_ui::animator::Animator::new(20, 150);
/// The message editor's text inset (`EditorImpl`'s scroll pane).
const MESSAGE_TEXT_INSET: f32 = 6.;

/// `DiffApplicationSettings.SHOW_LST_WORD_DIFFERENCES`, on by default.
const WORD_DIFFERENCES: &str = "SHOW_LST_WORD_DIFFERENCES";

pub(crate) fn highlights_words() -> bool {
    jolt_settings::AppProperties::get(WORD_DIFFERENCES).and_then(|value| value.as_bool()).unwrap_or(true)
}

pub(crate) fn toggle_words() {
    jolt_settings::AppProperties::set(WORD_DIFFERENCES, (!highlights_words()).into());
}

/// The open popup in the editor area: where it shows in the window, and the watch on its editor
/// that closes it.
pub(crate) struct PopupHost {
    pub popup: Entity<LineStatusPopup>,
    pub origin: gpui::Point<gpui::Pixels>,
    /// The editor it is over, whose changed words are marked meanwhile.
    pub editor: WeakEntity<Editor>,
    pub _watch: gpui::Subscription,
    pub _menus: Vec<gpui::Subscription>,
}

/// The commit field's state the popups share (`CommitChunkService`): the message, kept when a
/// popup closes (`saveTempChunkCommitMessage`), and each file's field (one per tracker).
pub(crate) struct ChunkCommitState {
    /// The project's folder.
    root: MachinePathBuf,
    message: String,
    files: HashMap<MachinePathBuf, ChunkFile>,
}

/// A file's commit field: whether it amends, the messages amending swapped (`AmendData`), and
/// its width (`forcedWidth`).
#[derive(Clone)]
struct ChunkFile {
    amend: bool,
    amend_data: AmendData,
    width: i32,
}

impl Default for ChunkFile {
    fn default() -> Self {
        Self { amend: false, amend_data: AmendData::default(), width: COMMIT_DEFAULT_WIDTH }
    }
}

struct CommitField {
    message: Entity<Editor>,
    view: Entity<CommitMessage>,
    bounds: FieldBounds,
    file: ChunkFile,
    /// The width animation while it runs.
    animation: Option<Task<()>>,
}

impl ChunkCommitState {
    pub fn new(root: MachinePathBuf) -> Self {
        let message = vcs_configuration::chunk_commit_message(&root);
        Self { root, message, files: HashMap::new() }
    }

    /// Keeps the message for the next time the project is open.
    pub fn store(&self) {
        vcs_configuration::set_chunk_commit_message(&self.root, &self.message);
    }

    /// The field for `path` as a popup opens (`setPopup`): the kept message, and the file's field
    /// back to its default width when the message is blank (`resetSize`).
    fn open(&mut self, path: &jolt_util::machine_path::MachinePath) -> (String, ChunkFile) {
        let file = self.files.entry(path.to_path_buf()).or_default();
        if self.message.trim().is_empty() {
            file.width = COMMIT_DEFAULT_WIDTH;
        }
        (self.message.clone(), file.clone())
    }
}

pub(crate) struct LineStatusPopup {
    editor: WeakEntity<Editor>,
    owner: WeakEntity<crate::editor_area::EditorArea>,
    path: MachinePathBuf,
    range: LineStatusRange,
    ranges: Vec<LineStatusRange>,
    /// The base's lines of the range.
    old: Vec<String>,
    /// The base's text, from which a commit of the range is made.
    base: Arc<String>,
    /// The old lines, none for new ones: the base's, or the staged ones and the base's.
    fragments: Vec<Fragment>,
    /// With the staging area, what the index has there, and the links.
    staging: Option<(Staging, staging::Links)>,
    /// Where it was asked for, and shows again.
    anchor: Option<gpui::Point<gpui::Pixels>>,
    /// The room that the window leaves (`LineStatusMarkerPopupPanel.getPreferredSize`).
    room: (f32, f32),
    /// The commit field's message and file before its editor exists, with changelists.
    commit_init: Option<(String, ChunkFile)>,
    commit: Option<CommitField>,
    /// The project's folder, for its messages.
    project: MachinePathBuf,
    /// The last messages, which show over the message.
    menu: ContextMenu,
    _history: Option<gpui::Subscription>,
}

impl LineStatusPopup {
    /// The popup for `range` of the file at `path`, among the editor's `ranges`, over `base`.
    pub fn new(
        editor: WeakEntity<Editor>,
        owner: WeakEntity<crate::editor_area::EditorArea>,
        (path, base): (MachinePathBuf, Arc<String>),
        (range, ranges): (LineStatusRange, Vec<LineStatusRange>),
        (origin, anchor): (gpui::Point<gpui::Pixels>, Option<gpui::Point<gpui::Pixels>>),
        staging: Option<Staging>,
        commit: Option<&mut ChunkCommitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let old = lines_of(&base, range.vcs_line1..range.vcs_line2);
        let mut fragment = |label: Option<SharedString>, lines: &[String]| {
            let text = content(&lines.concat()).to_owned();
            let mut document = Document::from_text(&text);
            document.set_language(&path);
            let (mut width, mut height) = Excerpt::field_size(&document, cx);
            if let Some(label) = &label {
                let (label_width, label_height) = Self::label_size(label, window, cx);
                (width, height) = (width.max(label_width), height + label_height + LABEL_GAP);
            }
            let editor = cx.new(|cx| Excerpt::field(Arc::new(document), Vec::new(), window, cx));
            Fragment { label, text, editor, size: (width, height) }
        };
        let fragments = match staging.as_ref().filter(|staging| staging.has_both()) {
            Some(staging) => {
                let staged = lines_of(&staging.text, staging.lines.line1..staging.lines.line2);
                // GitBundle `stage.content.staged`, `GitUtil.HEAD`.
                vec![fragment(Some("Staged".into()), &staged), fragment(Some("HEAD".into()), &old)]
            }
            None if old.is_empty() => Vec::new(),
            None => vec![fragment(None, &old)],
        };
        let staging = staging.map(|staging| {
            let links = staging::Links::new(&staging.lines, window, cx);
            (staging, links)
        });
        let frame = window.viewport_size();
        let room = (f32::from(frame.width) - WINDOW_GAP, f32::from(frame.height - origin.y) - WINDOW_GAP);
        let project = commit.as_ref().map(|state| state.root.clone()).unwrap_or_default();
        let commit_init = commit.map(|state| state.open(&path));
        Self {
            editor,
            owner,
            path,
            range,
            ranges,
            old,
            base,
            fragments,
            staging,
            anchor,
            room,
            commit_init,
            commit: None,
            project,
            menu: ContextMenu::default(),
            _history: None,
        }
    }

    /// The editor with the base's lines, if they are the only ones.
    pub fn fragment(&self) -> Option<&Entity<Editor>> {
        self.fragments.first().filter(|_| self.fragments.len() == 1).map(|fragment| &fragment.editor)
    }

    /// The editors with the staged lines and the last commit's, if both show.
    pub fn panes(&self) -> Vec<Entity<Editor>> {
        let panes = self.fragments.iter().filter(|_| self.fragments.len() > 1);
        panes.map(|fragment| fragment.editor.clone()).collect()
    }

    fn label_size(text: &SharedString, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let size = jolt_ui::fonts::small_font_size(theme.ui_font_size);
        let width = jolt_ui::text_metrics::java_string_width(text, &jolt_ui::fonts::ui_font(&theme.ui_font_family), size, window);
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        (f32::from(width), metrics.height as f32)
    }

    /// Marks the words that changed in the old lines, and says how to mark those in the `current` text
    /// (`installWordDiff`).
    pub fn word_highlighters(&mut self, current: &Document, cx: &mut Context<Self>) -> Vec<RangeHighlighter> {
        let range = self.range;
        if !highlights_words() || range.line1 == range.line2 {
            return Vec::new();
        }
        let index = |line: usize| if line < current.line_count() { current.char_index(line, 0) } else { current.len_chars() };
        let start = index(range.line1);
        let new = Utf16Text::new(content(&current.text(start, index(range.line2))));
        let mut compared: Vec<Vec<DiffFragment>> = Vec::new();
        // A pane without lines isn't compared (`hasStagedLines`, `hasVcsLines`).
        for fragment in self.fragments.iter().filter(|fragment| !fragment.text.is_empty()) {
            let old = Utf16Text::new(&fragment.text);
            let Ok(words) = jolt_diff::compare_words(&old.units, &new.units, ComparisonPolicy::Default) else { continue };
            let theme = cx.theme();
            let at = |word: &DiffFragment| old.char_offset(word.start_offset1)..old.char_offset(word.end_offset1);
            let marks = words.iter().map(|word| kind_of(word).inline(at(word), theme)).collect();
            fragment.editor.update(cx, |editor, cx| editor.set_highlighters(marks, cx));
            compared.push(words);
        }
        let words = match &compared[..] {
            [] => return Vec::new(),
            [words] => words.iter().map(|word| (word.start_offset2..word.end_offset2, kind_of(word))).collect(),
            [staged, vcs, ..] => staging::merged_words(staged, vcs),
        };
        let theme = cx.theme();
        let at = |range: Range<usize>| start + new.char_offset(range.start)..start + new.char_offset(range.end);
        let words = words.into_iter().map(|(range, kind)| kind.inline(at(range), theme));
        std::iter::once(DiffType::Modified.ignored_lines(range.line1..range.line2, theme)).chain(words).collect()
    }

    /// Whether the popup has the changelists group and the commit field.
    fn has_changelists(&self) -> bool {
        self.commit_init.is_some() || self.commit.is_some()
    }

    /// The toolbar's buttons: the tracker's five, and the changelists group.
    fn toolbar_width(&self) -> f32 {
        let buttons = if self.has_changelists() { 6. } else { 5. };
        buttons * jolt_ui::action_toolbar::BUTTON_WIDTH
    }

    /// The commit field's message and width.
    fn commit_message(&self, cx: &App) -> Option<(String, i32)> {
        match (&self.commit, &self.commit_init) {
            (Some(field), _) => Some((field.message.read(cx).text(), field.file.width)),
            (None, Some((message, file))) => Some((message.clone(), file.width)),
            _ => None,
        }
    }

    /// Whether the commit actions go under the message (`setupDocumentLengthTracker`): past the
    /// length limit, or on more than one line.
    fn actions_below(text: &str) -> bool {
        text.chars().count() > INLINED_ACTIONS_TEXT_LIMIT || text.split('\n').count() > 1
    }

    /// The commit field's size: its forced width, and its height (the message's lines, or the
    /// actions beside it, then the actions under it when they move there, in the border's
    /// insets), at most `MAX_HEIGHT`.
    fn commit_size(&self, cx: &App) -> Option<(f32, f32)> {
        let (text, width) = self.commit_message(cx)?;
        // The lines as the field wraps them.
        let lines = self.commit.as_ref().map_or_else(|| text.split('\n').count(), |field| field.message.read(cx).visual_lines(cx));
        let message = lines.max(1) as f32 * f32::from(Self::line_height(cx));
        let button = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let inner = if Self::actions_below(&text) { message + button } else { message.max(button) };
        Some((width as f32, (inner + 2. * commit_input_border::INSET).min(COMMIT_MAX_HEIGHT)))
    }

    /// The toolbar row's height: the toolbar in its padding, or the commit field when taller.
    fn row_height(&self, cx: &App) -> f32 {
        let toolbar = jolt_ui::action_toolbar::BUTTON_HEIGHT + 2. * TOOLBAR_PADDING_Y;
        self.commit_size(cx).map_or(toolbar, |(_, height)| toolbar.max(height))
    }

    /// The popup's size: the toolbar panel (its line border and insets around the toolbar and
    /// the commit field), and under it the fragment's lines inside their border; no larger than
    /// the window leaves room for.
    pub fn size(&self, cx: &App) -> (f32, f32) {
        let row = 1. + BORDER_INSETS.1 + self.toolbar_width() + self.additional_width(cx) + BORDER_INSETS.3 + 1.;
        let top = self.toolbar_height(cx);
        if self.fragments.is_empty() {
            return (row, top + 1.);
        }
        let width = self.fragments.iter().map(|fragment| fragment.size.0 + 2. * (1. + FRAGMENT_INSET)).fold(row, f32::max);
        let mut height = top + self.pane_heights().iter().sum::<f32>();
        if width > self.room.0 {
            height += HORIZONTAL_SCROLLBAR;
        }
        (width.min(self.room.0), if self.room.1 > 0. { height.min(self.room.1) } else { height })
    }

    /// The toolbar panel's height with its line at the top.
    fn toolbar_height(&self, cx: &App) -> f32 {
        1. + BORDER_INSETS.0 + self.row_height(cx) + BORDER_INSETS.2
    }

    /// How wide what is beside the toolbar is: the commit field or the links (`createAdditionalInfoPanel`).
    fn additional_width(&self, cx: &App) -> f32 {
        let links = self.staging.as_ref().map(|(_, links)| links.width());
        links.or_else(|| self.commit_size(cx).map(|(width, _)| width)).unwrap_or_default()
    }

    /// The heights of the old lines in their borders; two of them have one line between them.
    fn pane_heights(&self) -> Vec<f32> {
        let height = |(index, fragment): (usize, &Fragment)| fragment.size.1 + 2. * FRAGMENT_INSET + if index == 0 { 2. } else { 1. };
        self.fragments.iter().enumerate().map(height).collect()
    }

    /// Closes the popup (`closeActivePopup`).
    fn close(&self, cx: &mut App) {
        self.owner.update(cx, |area, cx| area.close_line_status_popup(cx)).ok();
    }

    /// Makes the commit field's message editor (`CommitMessage`), once the popup has its window.
    pub fn init_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, file)) = self.commit_init.take() else { return };
        let placeholder = jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", "commit.from.gutter.placeholder", &[], cx)
            .unwrap_or_else(|| "Commit this change".into());
        let view = commit_message::field(&self.project, &text, placeholder, window, cx);
        let message = view.read(cx).editor().clone();
        // The message is kept for the next popup, and the field and the window follow its size.
        cx.observe_in(&message, window, |this, message, _, cx| {
            let text = message.read(cx).text();
            this.owner.update(cx, |area, _| area.chunk_commit.message = text).ok();
            cx.notify();
        })
        .detach();
        // `setupResizing`: the field widens as it takes the focus.
        let focus = gpui::Focusable::focus_handle(message.read(cx), cx);
        cx.on_focus_in(&focus, window, |this, window, cx| this.widen(window, cx)).detach();
        self.commit = Some(CommitField { message, view, file, animation: None, bounds: FieldBounds::default() });
        self._history = Some(message_history::on_shortcut(cx, |this: &mut Self, window, cx| {
            let is_here = this.commit_focused(window, cx);
            if let Some(field) = this.commit.as_ref().filter(|_| is_here) {
                let (project, message, bounds) = (this.project.clone(), field.message.clone(), field.bounds.clone());
                message_history::show(this, |this| &mut this.menu, &project, (&message, &bounds), window, cx);
            }
            is_here
        }));
    }

    /// `CommitChunkPanel`'s animator: the width goes from the default towards the maximum over the
    /// frames, `(MAX_WIDTH - DEFAULT_WIDTH) / totalFrames * frame + DEFAULT_WIDTH` in integers; the
    /// last frame painted is the 19th, so it stops short of the maximum.
    fn widen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.commit.as_mut() else { return };
        if field.animation.is_some() || field.file.width != COMMIT_DEFAULT_WIDTH {
            return;
        }
        let start = Instant::now();
        field.animation = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let frame = COMMIT_ANIMATION.frame(start.elapsed());
                let running = this
                    .update(cx, |this, cx| {
                        let Some(field) = this.commit.as_mut() else { return false };
                        let Some(frame) = frame else {
                            field.animation = None;
                            return false;
                        };
                        let step = (COMMIT_MAX_WIDTH - COMMIT_DEFAULT_WIDTH) / 20;
                        field.file.width = step * frame as i32 + COMMIT_DEFAULT_WIDTH;
                        let (path, file) = (this.path.clone(), field.file.clone());
                        this.owner.update(cx, |area, _| area.chunk_commit.files.insert(path, file)).ok();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
                cx.background_executor().timer(COMMIT_ANIMATION.interval()).await;
            }
        }));
    }

    /// The amend toggle (`amendCommitToggle`).
    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.commit.as_mut() else { return };
        let amend = !field.file.amend;
        field.file.amend = amend;
        cx.notify();
        let repository = crate::git::Repository::discover(&self.path, cx).filter(|_| amend);
        let last = Box::pin(async move { repository?.last_commit_message().await.ok() });
        workers::detach(workers::then_in(last, self, window, cx, move |this, last, window, cx| {
            this.amend_toggled(amend, last, window, cx)
        }));
    }

    fn amend_toggled(&mut self, amend: bool, last: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.commit.as_mut().filter(|field| field.file.amend == amend) else { return };
        field.file.amend_data.toggled(amend, &self.project, last, &field.message, window, cx);
        let (path, file) = (self.path.clone(), field.file.clone());
        self.owner.update(cx, |area, _| area.chunk_commit.files.insert(path, file)).ok();
        cx.notify();
    }

    /// The text the commit takes for the file: the base with this range applied
    /// (`handlePartialCommit` with every other range excluded).
    fn committed_content(&self, cx: &App) -> Option<String> {
        let editor = self.editor.upgrade()?;
        Some(crate::partial_changes::content_with(&self.base, editor.read(cx).document().rope(), self.range))
    }

    /// `commitAction`: commits the range alone with the message (`CommitChunkWorkFlowHandler`,
    /// `LocalChangesCommitter`); the popup closes as it starts, the field's message and amend
    /// are cleared once it succeeds (`CommitStateCleaner`), and the result shows in a balloon.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(field) = &self.commit else { return };
        let message = field.message.read(cx).text();
        if message.trim().is_empty() {
            return;
        }
        let Some(content) = self.committed_content(cx) else { return };
        let Some(repository) = crate::git::Repository::discover(&self.path, cx) else { return };
        let (amend, path, owner, project) = (field.file.amend, self.path.clone(), self.owner.clone(), self.project.clone());
        // `saveCommitMessageBeforeCommit`.
        vcs_configuration::save_commit_message(&self.project, message.trim_end());
        self.close(cx);
        let content = owner.read_with(cx, |area, cx| area.encoded(&path, &content, cx)).unwrap_or_else(|_| content.into_bytes());
        let task = cx.background_spawn({
            let message = message.clone();
            let part = jolt_git::PartialFile { path: crate::git::plain(&path), old_path: None, content };
            let content = jolt_git::CommitContent { parts: vec![part], ..Default::default() };
            async move {
                let content = GitCommitted::Files { unversioned: Vec::new(), content };
                repository.commit(&message, content, amend).await.map_err(|error| error.to_string())
            }
        });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| {
                if result.is_ok() {
                    owner
                        .update(cx, |area, cx| {
                            area.chunk_commit.message.clear();
                            area.chunk_commit.files.remove(&path);
                            cx.emit(crate::editor_area::EditorAreaEvent::VcsChanged);
                        })
                        .ok();
                }
                crate::workbench::notify_commit_result(project.as_path(), 1, &message, result, cx);
            });
        })
        .detach();
    }

    fn line_height(cx: &App) -> gpui::Pixels {
        let theme = cx.theme();
        jolt_editor::metrics::EditorMetrics::new(
            &theme.editor_font_family,
            theme.editor_font_size,
            jolt_editor::metrics::Spacing::of(theme),
            cx,
        )
        .line_height_px()
    }

    /// `ShowPrevChangeMarkerAction` and `ShowNextChangeMarkerAction`: the caret goes to the
    /// neighbouring change, whose popup replaces this one.
    fn show_neighbour(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.ranges.iter().position(|range| *range == self.range).unwrap_or(0);
        let target = if next { self.ranges.get(index + 1) } else { index.checked_sub(1).and_then(|i| self.ranges.get(i)) };
        let Some(&target) = target else { return };
        let (editor, owner, path) = (self.editor.clone(), self.owner.clone(), self.path.clone());
        self.close(cx);
        let Some(editor) = editor.upgrade() else { return };
        window.defer(cx, move |window, cx| {
            owner.update(cx, |area, cx| area.scroll_and_show_change(&editor, &path, target, window, cx)).ok();
        });
    }

    /// The links' actions: stages what isn't staged of the change, or takes back what is.
    fn stage(&mut self, stages: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), owner, path) = (self.editor.upgrade(), self.owner.clone(), self.path.clone()) else { return };
        let (change, anchor) = ((self.range, stages), self.anchor);
        window.defer(cx, move |window, cx| {
            owner.update(cx, |area, cx| area.stage_change(&editor, &path, change, anchor, window, cx)).ok();
        });
    }

    /// Whether something of the change can be rolled back: with the staging area, what isn't staged.
    fn can_roll_back(&self) -> bool {
        self.staging.as_ref().is_none_or(|(staging, _)| staging.lines.has_unstaged)
    }

    /// The popup's action whose shortcut was pressed in its editor (`LineStatusMarkerPopupPanel.buildToolbar`,
    /// `createStageLinkButton`), before the editor's own: `id` is what the keymap has for the same keys.
    pub fn action_of_shortcut(&self, id: &str, cx: &App) -> Option<PopupAction> {
        let strokes = |id: &str| jolt_ui::popup_menu::ActionKeystrokes::of(id, cx);
        let pressed = strokes(id);
        let is_pressed = |ids: &[&str]| ids.contains(&id) || ids.iter().any(|id| strokes(id).iter().any(|stroke| pressed.contains(stroke)));
        let index = self.ranges.iter().position(|range| *range == self.range).unwrap_or(0);
        let lines = self.staging.as_ref().map(|(staging, _)| staging.lines);
        let diff: &[&str] = if lines.is_some() { &["Diff.ShowDiff"] } else { &["Vcs.ShowDiffChangedLines", "Diff.ShowDiff"] };
        if index > 0 && is_pressed(&["VcsShowPrevChangeMarker"]) {
            Some(PopupAction::Previous)
        } else if index + 1 < self.ranges.len() && is_pressed(&["VcsShowNextChangeMarker"]) {
            Some(PopupAction::Next)
        } else if self.can_roll_back() && is_pressed(&["Vcs.RollbackChangedLines"]) {
            Some(PopupAction::Rollback)
        } else if is_pressed(diff) {
            Some(PopupAction::ShowDiff)
        } else if !self.old.is_empty() && is_pressed(&["$Copy"]) {
            Some(PopupAction::Copy)
        } else if lines.is_some_and(|lines| lines.has_unstaged) && is_pressed(&["Git.Stage.Add"]) {
            Some(PopupAction::Stage)
        } else if lines.is_some_and(|lines| lines.has_staged) && is_pressed(&["Git.Stage.Reset"]) {
            Some(PopupAction::Unstage)
        } else {
            None
        }
    }

    pub fn perform(&mut self, action: PopupAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            PopupAction::Previous => self.show_neighbour(false, window, cx),
            PopupAction::Next => self.show_neighbour(true, window, cx),
            PopupAction::Rollback => self.rollback(window, cx),
            PopupAction::ShowDiff => self.show_diff(window, cx),
            PopupAction::Copy => self.copy(window, cx),
            PopupAction::Stage => self.stage(true, window, cx),
            PopupAction::Unstage => self.stage(false, window, cx),
        }
    }

    /// `RollbackLineStatusAction.rollback`: the range's lines become the base's again.
    fn rollback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.range;
        self.close(cx);
        let (Some(editor), path) = (self.editor.upgrade(), self.path.clone()) else { return };
        editor.update(cx, |editor, cx| editor.move_caret_to_change(range, cx));
        self.owner.update(cx, |area, cx| area.roll_back_changes(&editor, &path, vec![range], window, cx)).ok();
    }

    /// `ShowLineStatusRangeDiffAction`: the range's lines in a comparison of their own.
    fn show_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        let Some(editor) = self.editor.upgrade() else { return };
        let (path, base, range) = (self.path.clone(), self.base.clone(), self.range);
        let show = |area: &mut crate::editor_area::EditorArea, cx: &mut Context<crate::editor_area::EditorArea>| {
            area.show_range_diff(&path, &base, &editor, range, window, cx)
        };
        self.owner.update(cx, show).ok();
    }

    /// `CopyLineStatusRangeAction`: the base's lines of the range.
    pub fn copy(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        jolt_ui::clipboard::write(self.old.concat(), cx);
    }
}

impl LineStatusPopup {
    /// The commit field (`CommitChunkPanel`): the message editor in `CommitInputBorder`, with the
    /// amend toggle and the commit action beside it, or under it for a long message.
    fn render_commit_field(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let field = self.commit.as_ref()?;
        let (width, height) = self.commit_size(cx)?;
        let theme = cx.theme();
        let text = field.message.read(cx).text();
        let below = Self::actions_below(&text);
        let focused = jolt_ui::popup_window::contains_focus(&gpui::Focusable::focus_handle(field.message.read(cx), cx), window, cx);
        // `Spec.INPUT_BACKGROUND`: the scheme's background, inside the border too.
        let background = jolt_ui::current_theme::editor::background(theme);
        let border = commit_input_border::commit_input_border(focused, background, cx);
        let vcs = |key: &str| jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", key, &[], cx).unwrap_or_default();
        let amend_text = vcs("checkbox.amend").replacen(['_', '&'], "", 1);
        // `CommonShortcuts.getCtrlEnter`: Command with Enter on macOS, Control elsewhere.
        let mac = cfg!(target_os = "macos");
        let commit_shortcut = jolt_ui::keymap_text::shortcut_text(&[(!mac, false, false, mac, "enter")]);
        let amend_icon = "AmendInline.svg";
        let actions = ActionToolbar::new("lst-commit-actions")
            .insets_x(0., 0.)
            .height(jolt_ui::action_toolbar::BUTTON_HEIGHT)
            .button(
                ActionButton::new("lst-amend", amend_icon)
                    .help(
                        jolt_ui::help_tooltip::HelpTooltip::new(amend_text)
                            .shortcut(jolt_ui::popup_menu::ActionShortcuts::text("Vcs.ToggleAmendCommitMode", cx)),
                    )
                    .pushed(field.file.amend, jolt_ui::current_theme::action_button::pressed_background(theme), gpui::transparent_black())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx))),
            )
            .separator()
            .button(
                ActionButton::new("lst-commit", "CommitInline.svg")
                    .help(
                        jolt_ui::help_tooltip::HelpTooltip::new(vcs("commit.from.gutter.placeholder"))
                            .shortcut(Some(commit_shortcut.into())),
                    )
                    .disabled(text.trim().is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
            );
        let actions_width = actions.preferred_width(cx.theme());
        let button = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let inset = commit_input_border::INSET;
        let message = div()
            .absolute()
            .left(px(inset))
            .top(px(inset))
            .right(px(inset + if below { 0. } else { actions_width }))
            .bottom(px(inset + if below { button } else { 0. }))
            .pl(px(MESSAGE_TEXT_INSET))
            .overflow_hidden()
            .child(field.bounds.track())
            .child(field.view.clone());
        let actions = div().absolute().right(px(inset)).w(px(actions_width)).h(px(button)).child(actions);
        let actions = if below { actions.bottom(px(inset)) } else { actions.top(px(inset)) };
        Some(
            div()
                .flex_none()
                .w(px(width))
                .h(px(height))
                .pl(px(COMMIT_LEFT_GAP))
                .child(div().relative().size_full().child(border).child(message).child(actions))
                .into_any_element(),
        )
    }

    /// Whether the commit field has the focus, where its own shortcuts apply.
    fn commit_focused(&self, window: &Window, cx: &App) -> bool {
        self.commit.as_ref().is_some_and(|field| gpui::Focusable::focus_handle(field.message.read(cx), cx).contains_focused(window, cx))
    }

    /// `CommonShortcuts.getCtrlEnter`: Command and Enter on macOS, Control and Enter elsewhere.
    fn commit_keystroke() -> &'static str {
        if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }
    }

    /// The commit field's own shortcuts (`registerCustomShortcutSet` on the panel), for keys no
    /// action is bound to: commit, and amend with Toggle Amend Commit Mode's.
    fn commit_shortcuts(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_focused(window, cx) {
            return;
        }
        let stroke = &event.keystroke;
        if gpui::Keystroke::parse(Self::commit_keystroke())
            .is_ok_and(|commit| commit.modifiers == stroke.modifiers && commit.key == stroke.key)
        {
            cx.stop_propagation();
            self.commit(cx);
        } else if jolt_ui::popup_menu::ActionKeystrokes::matches("Vcs.ToggleAmendCommitMode", stroke, cx) {
            cx.stop_propagation();
            self.toggle_amend(window, cx);
        }
    }

    /// The same shortcuts when the keymap binds their keys to an action, which gpui dispatches
    /// before key listeners: the panel's shortcuts come before the editor's actions, as a
    /// component's custom shortcuts do in IntelliJ (⌘⏎ is Split Line in the editor).
    fn commit_shortcut_actions(&mut self, action: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_focused(window, cx) {
            return;
        }
        let strokes_of =
            |id: &str| cx.try_global::<jolt_ui::popup_menu::ActionKeystrokes>().map(|strokes| (strokes.0)(id)).unwrap_or_default();
        let strokes = strokes_of(&action.id);
        let amend = strokes_of("Vcs.ToggleAmendCommitMode");
        if action.id == "Vcs.ToggleAmendCommitMode" || strokes.iter().any(|stroke| amend.contains(stroke)) {
            cx.stop_propagation();
            self.toggle_amend(window, cx);
        } else if strokes.iter().any(|stroke| stroke == Self::commit_keystroke()) {
            cx.stop_propagation();
            self.commit(cx);
        }
    }
}

impl LineStatusPopup {
    /// The old lines, in `height`: alone, or the staged ones over the last commit's, each under its label.
    fn render_fragments(&self, height: f32, border: gpui::Hsla, background: gpui::Hsla, cx: &App) -> Vec<gpui::AnyElement> {
        let theme = cx.theme();
        let label_size = jolt_ui::fonts::small_font_size(theme.ui_font_size);
        let label_color = theme.color_or("Label.disabledForeground", 0x6F737A);
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, label_size, gpui::FontWeight::NORMAL, cx);
        let heights = match self.pane_heights()[..] {
            [first, second] => vec![staging::pane_heights((first, second), height).0, staging::pane_heights((first, second), height).1],
            _ => vec![height],
        };
        let pane = |(index, (fragment, height)): (usize, (&Fragment, f32))| {
            let label = fragment.label.clone().map(|text| {
                let line = div().absolute().top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)));
                let line = line.line_height(metrics.line_height()).text_size(label_size).text_color(label_color);
                div().relative().flex_none().h(px(metrics.height as f32 + LABEL_GAP)).child(line.whitespace_nowrap().child(text))
            });
            div()
                .id(("lst-fragment", index))
                .occlude()
                .flex_none()
                .flex()
                .flex_col()
                .h(px(height))
                .border_1()
                .when(index > 0, |d| d.border_t_0())
                .border_color(border)
                .bg(background)
                .p(px(FRAGMENT_INSET))
                .children(label)
                .child(div().flex_1().min_h_0().child(fragment.editor.clone()))
                .into_any_element()
        };
        self.fragments.iter().zip(heights).enumerate().map(pane).collect()
    }
}

impl Render for LineStatusPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let commit_field = self.render_commit_field(window, cx);
        let row_height = self.row_height(cx);
        let theme = cx.theme();
        // `getBorderColor`: `VersionControl.MarkerPopup.borderColor`.
        let border = theme.color_or("VersionControl.MarkerPopup.borderColor", 0x4B4B4B);
        let toolbar_background = theme
            .color_opt("VersionControl.MarkerPopup.Toolbar.background")
            .unwrap_or_else(|| theme.color_or("Panel.background", 0x2B2D30));
        // `getEditorBackgroundColor`: the scheme's `CHANGED_LINES_POPUP`, else that of the caret's row, else the editor's.
        let fragment_background = theme
            .scheme_color("CHANGED_LINES_POPUP")
            .or_else(|| theme.scheme_color("CARET_ROW_COLOR"))
            .unwrap_or_else(|| jolt_ui::current_theme::editor::background(theme));
        let index = self.ranges.iter().position(|range| *range == self.range).unwrap_or(0);
        let icon = |reference: &str, fallback: &'static str| jolt_icons::action_icon(reference).unwrap_or(fallback);
        // `toolbarComponent.setBorder(JBUI.Borders.empty(3, 0))` replaces the toolbar's own insets:
        // none across, and the 3 above and below the popup pads it with.
        let toolbar = ActionToolbar::new("line-status-toolbar")
            .insets_x(0., 0.)
            .height(jolt_ui::action_toolbar::BUTTON_HEIGHT)
            .button(
                ActionButton::new("lst-prev", icon("AllIcons.Actions.PreviousOccurence", "expui/general/up.svg"))
                    // `LineStatusMarkerPopupActions.RangeMarkerAction` copies its action's text and shortcuts.
                    .action("VcsShowPrevChangeMarker", None)
                    .disabled(index == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.show_neighbour(false, window, cx))),
            )
            .button(
                ActionButton::new("lst-next", icon("AllIcons.Actions.NextOccurence", "expui/general/down.svg"))
                    .action("VcsShowNextChangeMarker", None)
                    .disabled(index + 1 >= self.ranges.len())
                    .on_click(cx.listener(|this, _, window, cx| this.show_neighbour(true, window, cx))),
            )
            .button(
                ActionButton::new("lst-rollback", icon("AllIcons.Actions.Rollback", "expui/vcs/revert.svg"))
                    .action("Vcs.RollbackChangedLines", None)
                    .disabled(!self.can_roll_back())
                    .on_click(cx.listener(|this, _, window, cx| this.rollback(window, cx))),
            )
            .button(
                ActionButton::new("lst-diff", icon("AllIcons.Actions.Diff", "expui/vcs/diff.svg"))
                    .help(if self.staging.is_some() {
                        // `StageShowDiffAction`.
                        jolt_ui::help_tooltip::HelpTooltip::for_action("Diff.ShowDiff", None, cx)
                    } else {
                        // `ShowLineStatusRangeDiffAction`: its own shortcuts, then Show Diff's.
                        jolt_ui::help_tooltip::HelpTooltip::for_action("Vcs.ShowDiffChangedLines", None, cx).shortcut(
                            jolt_ui::popup_menu::ActionShortcuts::text("Vcs.ShowDiffChangedLines", cx)
                                .or_else(|| jolt_ui::popup_menu::ActionShortcuts::text("Diff.ShowDiff", cx)),
                        )
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.show_diff(window, cx))),
            )
            .button(
                // `range.hasVcsLines`.
                ActionButton::new("lst-copy", icon("AllIcons.Actions.Copy", "expui/general/copy.svg"))
                    .action("$Copy", None)
                    .disabled(self.old.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
            );
        // `createChangeListActions`: the changelists group (with one changelist, only New
        // Changelist); Jolt has no changelists, so it does nothing yet.
        let toolbar = if self.has_changelists() {
            let text = jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", "ex.changelists", &[], cx).unwrap_or_default();
            toolbar.button(
                ActionButton::new("lst-changelists", icon("AllIcons.Vcs.Changelist", "expui/vcs/changelist.svg"))
                    .dropdown(true)
                    .help(jolt_ui::help_tooltip::HelpTooltip::new(text))
                    .unported(),
            )
        } else {
            toolbar
        };
        let toolbar_width = toolbar.preferred_width(cx.theme()) + self.additional_width(cx) + BORDER_INSETS.1 + BORDER_INSETS.3 + 2.;
        let links = self.staging.as_ref().map(|(_, links)| links.render(row_height, window, cx));
        let has_fragment = !self.fragments.is_empty();
        let (width, height) = self.size(cx);
        let panes = self.render_fragments(height - self.toolbar_height(cx), border, fragment_background, cx);
        // The panel's painted parts take the mouse; the space right of the toolbar passes it to
        // the editor (`emptyPanel`'s `transferEvent`).
        div()
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(Self::commit_shortcuts))
            .capture_action(cx.listener(Self::commit_shortcut_actions))
            .child(
                div().flex().child(
                    div()
                        .id("lst-toolbar-panel")
                        .occlude()
                        .flex_none()
                        .flex()
                        .items_start()
                        .w(px(toolbar_width))
                        .h(px(row_height + BORDER_INSETS.0 + BORDER_INSETS.2 + 1. + if has_fragment { 0. } else { 1. }))
                        .bg(toolbar_background)
                        .border_color(border)
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .when(!has_fragment, |d| d.border_b_1())
                        .pt(px(BORDER_INSETS.0))
                        .pl(px(BORDER_INSETS.1))
                        .pr(px(BORDER_INSETS.3))
                        // The toolbar at the top of its column (`addToTop`), padded 3 above and
                        // below (`empty(3, 0)`).
                        .child(div().flex_none().w(px(self.toolbar_width())).py(px(TOOLBAR_PADDING_Y)).child(toolbar))
                        .children(links)
                        .children(commit_field),
                ),
            )
            .children(panes)
            .children(self.menu.render(window))
    }
}

use gpui::prelude::FluentBuilder as _;
