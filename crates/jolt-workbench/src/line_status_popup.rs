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
// - platform/vcs-impl/src/com/intellij/vcs/commit/CommitInputBorder.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/AmendCommitHandlerImpl.kt

//! A VCS marker's popup (`LineStatusMarkerPopupPanel`): a toolbar with the previous and next
//! change, rollback, the diff and copy, over the base's lines of the range. With changelists
//! (`ChangelistsLocalLineStatusTracker`), the toolbar adds the changelists group, and a field
//! beside it commits the range alone (`CommitChunkPanel`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Task, WeakEntity,
    Window, div, px,
};
use jolt_diff::{ComparisonPolicy, Utf16Text};
use jolt_editor::line_status::LineStatusRange;
use jolt_editor::markup::RangeHighlighter;
use jolt_editor::{Document, Editor, Excerpt};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::{ActionButton, ActiveTheme as _};

use crate::diff_viewer::DiffType;

/// `LineStatusMarkerPopupPanel`'s toolbar border: `JBUI.Borders.empty(3, 0)` around the toolbar,
/// then `VersionControl.MarkerPopup.borderInsets`, `JBUI.insets(3, 8, 3, 10)` in the New UI.
const TOOLBAR_PADDING_Y: f32 = 3.;
const BORDER_INSETS: (f32, f32, f32, f32) = (3., 8., 3., 10.);
/// `createEditorFragmentBorder`: a one-pixel line, then two pixels empty.
const FRAGMENT_INSET: f32 = 2.;
/// `getPreferredSize`: the least gap to the window's edges, and the room for a scroll bar.
const WINDOW_GAP: f32 = 10.;
const HORIZONTAL_SCROLLBAR: f32 = 20.;

/// Lines without the last one's break (`DiffUtil.getLinesContent`).
fn content(lines: &str) -> &str {
    lines.strip_suffix('\n').unwrap_or(lines)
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
/// `CommitInputBorder.COMMIT_BORDER_INSET`, and `DarculaUIUtil.paddings()` inside it.
const COMMIT_BORDER_INSET: f32 = 3.;
const COMMIT_BORDER_PADDING: f32 = 1.;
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
    pub _menu: Option<gpui::Subscription>,
}

/// The commit field's state the popups share (`CommitChunkService`): the message, kept when a
/// popup closes (`saveTempChunkCommitMessage`), and each file's field (one per tracker).
#[derive(Default)]
pub(crate) struct ChunkCommitState {
    message: String,
    files: HashMap<PathBuf, ChunkFile>,
}

/// A file's commit field: whether it amends, the messages amending swapped (`AmendData`), and
/// its width (`forcedWidth`).
#[derive(Clone)]
struct ChunkFile {
    amend: bool,
    amend_data: Option<(String, String)>,
    width: i32,
}

impl Default for ChunkFile {
    fn default() -> Self {
        Self { amend: false, amend_data: None, width: COMMIT_DEFAULT_WIDTH }
    }
}

struct CommitField {
    message: Entity<Editor>,
    file: ChunkFile,
    /// The width animation while it runs.
    animation: Option<Task<()>>,
}

impl ChunkCommitState {
    /// The field for `path` as a popup opens (`setPopup`): the kept message, and the file's field
    /// back to its default width when the message is blank (`resetSize`).
    fn open(&mut self, path: &std::path::Path) -> (String, ChunkFile) {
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
    path: PathBuf,
    range: LineStatusRange,
    ranges: Vec<LineStatusRange>,
    /// The base's lines of the range.
    old: Vec<String>,
    /// The base's text, from which a commit of the range is made.
    base: Arc<String>,
    /// The base's lines in an editor, and the size that shows all of them.
    fragment: Option<(Entity<Editor>, (f32, f32))>,
    /// The room that the window leaves (`LineStatusMarkerPopupPanel.getPreferredSize`).
    room: (f32, f32),
    /// The commit field's message and file before its editor exists, with changelists.
    commit_init: Option<(String, ChunkFile)>,
    commit: Option<CommitField>,
}

impl LineStatusPopup {
    /// The popup for `range` of the file at `path`, among the editor's `ranges`, over `base`.
    pub fn new(
        editor: WeakEntity<Editor>,
        owner: WeakEntity<crate::editor_area::EditorArea>,
        (path, base): (PathBuf, Arc<String>),
        (range, ranges): (LineStatusRange, Vec<LineStatusRange>),
        origin: gpui::Point<gpui::Pixels>,
        commit: Option<&mut ChunkCommitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let old: Vec<String> =
            base.split_inclusive('\n').skip(range.vcs_line1).take(range.vcs_line2 - range.vcs_line1).map(str::to_owned).collect();
        let fragment = (!old.is_empty()).then(|| {
            let mut document = Document::from_text(content(&old.concat()));
            document.set_language(&path);
            let size = Excerpt::field_size(&document, cx);
            (cx.new(|cx| Excerpt::field(Arc::new(document), Vec::new(), window, cx)), size)
        });
        let frame = window.viewport_size();
        let room = (f32::from(frame.width) - WINDOW_GAP, f32::from(frame.height - origin.y) - WINDOW_GAP);
        let commit_init = commit.map(|state| state.open(&path));
        Self { editor, owner, path, range, ranges, old, base, fragment, room, commit_init, commit: None }
    }

    pub fn fragment(&self) -> Option<&Entity<Editor>> {
        self.fragment.as_ref().map(|(editor, _)| editor)
    }

    /// Marks the words that changed in the old lines, and says how to mark those in the `current` text
    /// (`installWordDiff`).
    pub fn word_highlighters(&mut self, current: &Document, cx: &mut Context<Self>) -> Vec<RangeHighlighter> {
        let range = self.range;
        let Some((fragment, _)) = self.fragment.as_ref().filter(|_| highlights_words() && range.line1 < range.line2) else {
            return Vec::new();
        };
        let index = |line: usize| if line < current.line_count() { current.char_index(line, 0) } else { current.len_chars() };
        let start = index(range.line1);
        let texts = [self.old.concat(), current.text(start, index(range.line2))].map(|text| Utf16Text::new(content(&text)));
        let Ok(words) = jolt_diff::compare_words(&texts[0].units, &texts[1].units, ComparisonPolicy::Default) else { return Vec::new() };
        let theme = cx.theme();
        let kinds = words.iter().map(|word| DiffType::of(word.start_offset1 == word.end_offset1, word.start_offset2 == word.end_offset2));
        let (mut old, mut new) = (Vec::new(), vec![DiffType::Modified.ignored_lines(range.line1..range.line2, theme)]);
        for (word, kind) in words.iter().zip(kinds) {
            let at = |text: &Utf16Text, start: usize, end: usize| text.char_offset(start)..text.char_offset(end);
            old.push(kind.inline(at(&texts[0], word.start_offset1, word.end_offset1), theme));
            let inner = at(&texts[1], word.start_offset2, word.end_offset2);
            new.push(kind.inline(start + inner.start..start + inner.end, theme));
        }
        fragment.update(cx, |editor, cx| editor.set_highlighters(old, cx));
        new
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
        let lines = text.split('\n').count().max(1);
        let message = lines as f32 * f32::from(Self::line_height(cx));
        let button = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let inner = if Self::actions_below(&text) { message + button } else { message.max(button) };
        Some((width as f32, (inner + 2. * COMMIT_BORDER_INSET).min(COMMIT_MAX_HEIGHT)))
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
        let commit_width = self.commit_size(cx).map_or(0., |(width, _)| width);
        let row = 1. + BORDER_INSETS.1 + self.toolbar_width() + commit_width + BORDER_INSETS.3 + 1.;
        let top = 1. + BORDER_INSETS.0 + self.row_height(cx) + BORDER_INSETS.2;
        let Some((_, (width, lines))) = self.fragment else { return (row, top + 1.) };
        let (width, mut height) = (row.max(width + 2. * (1. + FRAGMENT_INSET)), top + lines + 2. * (1. + FRAGMENT_INSET));
        if width > self.room.0 {
            height += HORIZONTAL_SCROLLBAR;
        }
        (width.min(self.room.0), if self.room.1 > 0. { height.min(self.room.1) } else { height })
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
        let message = cx.new(|cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text(&text)), window, cx);
            editor.set_embedded(placeholder, cx);
            // `CommitMessage`'s `EditorTextField`: a one-pixel caret (`setupTextFieldEditor`).
            editor.set_line_cursor_width(1., cx);
            editor
        });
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
        self.commit = Some(CommitField { message, file, animation: None });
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

    /// The amend toggle (`amendCommitToggle`, `NonModalAmendCommitHandler.amendCommitModeToggled`):
    /// amending puts the last commit's message in the field unless it says the same already
    /// (`AmendCommitHandlerImpl.setAmendMessage`); leaving it puts the earlier message back if
    /// the amended one wasn't changed (`restoreBeforeAmendMessage`).
    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.commit.as_mut() else { return };
        field.file.amend = !field.file.amend;
        let current = field.message.read(cx).text();
        let same = |a: &str, b: &str| a.split_whitespace().eq(b.split_whitespace());
        let replacement = if field.file.amend {
            jolt_git::Repository::discover(&self.path)
                .and_then(|repository| repository.last_commit_message().ok())
                .filter(|amend| !amend.trim().is_empty() && !same(&current, amend))
                .inspect(|amend| field.file.amend_data = Some((current.clone(), amend.clone())))
        } else {
            field.file.amend_data.take().filter(|(_, amend)| *amend == current).map(|(before, _)| before)
        };
        if let Some(text) = replacement {
            // `setCommitMessageAndFocus`: the message, then the focus with all of it selected
            // (`CommitMessage.requestFocusInMessage`).
            let message = field.message.clone();
            message.update(cx, |editor, cx| {
                editor.set_text(&text, text.chars().count(), cx);
                editor.select_all(cx);
            });
            let focus = gpui::Focusable::focus_handle(message.read(cx), cx);
            window.focus(&focus, cx);
        }
        let (path, file) = (self.path.clone(), field.file.clone());
        self.owner.update(cx, |area, _| area.chunk_commit.files.insert(path, file)).ok();
        cx.notify();
    }

    /// The text the commit takes for the file: the base with this range applied
    /// (`handlePartialCommit` with every other range excluded).
    fn committed_content(&self, cx: &App) -> Option<String> {
        let editor = self.editor.upgrade()?;
        let current = editor.read(cx).text();
        let base: Vec<&str> = self.base.split_inclusive('\n').collect();
        let lines: Vec<&str> = current.split_inclusive('\n').collect();
        let range = self.range;
        let mut content: String = base[..range.vcs_line1.min(base.len())].concat();
        content.push_str(&lines[range.line1.min(lines.len())..range.line2.min(lines.len())].concat());
        let rest = base[range.vcs_line2.min(base.len())..].concat();
        // A changed last line without a line break, with the base's lines after it.
        if !rest.is_empty() && !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&rest);
        Some(content)
    }

    /// `commitAction`: commits the range alone with the message (`CommitChunkWorkFlowHandler`,
    /// `LocalChangesCommitter`); the popup closes as it starts, the field's message and amend
    /// are cleared once it succeeds (`CommitStateCleaner`), and the result shows in a balloon.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = &self.commit else { return };
        let message = field.message.read(cx).text();
        if message.trim().is_empty() {
            return;
        }
        let Some(content) = self.committed_content(cx) else { return };
        let Some(repository) = jolt_git::Repository::discover(&self.path) else { return };
        let (amend, path, owner, main) = (field.file.amend, self.path.clone(), self.owner.clone(), window.window_handle());
        self.close(cx);
        let task = cx.background_spawn({
            let (message, path) = (message.clone(), path.clone());
            async move { repository.commit_partial(&message, &path, content.as_bytes(), amend).map_err(|error| error.to_string()) }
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
                main.update(cx, |_, window, cx| crate::workbench::notify_commit_result(window, 1, &message, result, cx)).ok();
            });
        })
        .detach();
    }

    fn line_height(cx: &App) -> gpui::Pixels {
        let theme = cx.theme();
        jolt_editor::metrics::EditorMetrics::new(
            &theme.editor_font_family,
            theme.editor_font_size,
            theme.editor_line_spacing.unwrap_or(jolt_editor::metrics::DEFAULT_LINE_SPACING),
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

    /// `RollbackLineStatusAction.rollback`: the range's lines become the base's again.
    fn rollback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.range;
        let old: String = self.old.concat();
        self.close(cx);
        let rollback = move |editor: &mut jolt_editor::Editor, _: &mut Window, cx: &mut Context<jolt_editor::Editor>| {
            let document = editor.document().clone();
            let lines = document.line_count();
            let index = |line: usize| if line < lines { document.char_index(line, 0) } else { document.len_chars() };
            let (start, end) = (index(range.line1), index(range.line2));
            // At the end of a document without a final line break, the line break moves with
            // the text: the base's last line has one where the document's has none.
            let ends_with_break = document.len_chars() == 0 || document.text(document.len_chars() - 1, document.len_chars()) == "\n";
            let text = if end == document.len_chars() && !ends_with_break && old.ends_with('\n') {
                old.trim_end_matches('\n').to_owned()
            } else if start == document.len_chars() && !ends_with_break && !old.is_empty() {
                format!("\n{}", old.trim_end_matches('\n'))
            } else {
                old.clone()
            };
            editor.replace_range(start, end, &text, cx);
        };
        self.editor.update(cx, |editor, cx| editor.change_with_access(rollback, window, cx)).ok();
    }

    /// `ShowLineStatusRangeDiffAction`: the file's changes in the comparison tab.
    fn show_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        let path = self.path.clone();
        let Some(repository) = jolt_git::Repository::discover(&path) else { return };
        let relative = path.strip_prefix(repository.root()).unwrap_or(&path).to_path_buf();
        let change = jolt_git::Change { path: relative, status: jolt_git::FileStatus::Modified, old_path: None };
        let request = crate::change_diff::ChangeRequest::local(repository.root(), &change, repository.head().as_deref());
        self.owner.update(cx, |area, cx| area.show_change_diff(vec![request], 0, crate::editor_area::DiffSource::Chain, window, cx)).ok();
    }

    /// `CopyLineStatusRangeAction`: the base's lines of the range.
    pub fn copy(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        jolt_ui::clipboard::write(self.old.concat(), cx);
        self.close(cx);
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
        let arc = theme.int("Component.arc", 8) as f32;
        let ring =
            if focused { theme.color_or("Component.focusColor", 0x3871E1) } else { theme.color_or("Component.borderColor", 0x40434A) };
        let border = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                use jolt_ui::{darcula, java2d::fill_even_odd};
                let pad = COMMIT_BORDER_PADDING;
                let (x, y) = (f32::from(bounds.origin.x) + pad, f32::from(bounds.origin.y) + pad);
                let (w, h) = (f32::from(bounds.size.width) - 2. * pad, f32::from(bounds.size.height) - 2. * pad);
                fill_even_odd(&darcula::inside_component_border(x, y, w, h, arc), background, bounds, window, cx);
                fill_even_odd(&darcula::component_border(x, y, w, h, focused, darcula::BW, arc), ring, bounds, window, cx);
            },
        )
        .absolute()
        .size_full();
        let vcs = |key: &str| jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", key, &[], cx).unwrap_or_default();
        let amend_text = vcs("checkbox.amend").replacen(['_', '&'], "", 1);
        // `CommonShortcuts.getCtrlEnter`: Command with Enter on macOS, Control elsewhere.
        let mac = cfg!(target_os = "macos");
        let commit_shortcut = jolt_ui::popup_menu::mac_shortcut_text(&[(!mac, false, false, mac, "enter")]);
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
                    .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
            );
        let actions_width = actions.preferred_width(cx.theme());
        let button = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let inset = COMMIT_BORDER_INSET;
        let message = div()
            .absolute()
            .left(px(inset))
            .top(px(inset))
            .right(px(inset + if below { 0. } else { actions_width }))
            .bottom(px(inset + if below { button } else { 0. }))
            .pl(px(MESSAGE_TEXT_INSET))
            .overflow_hidden()
            .child(field.message.clone());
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
            self.commit(window, cx);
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
            self.commit(window, cx);
        }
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
                    .on_click(cx.listener(|this, _, window, cx| this.rollback(window, cx))),
            )
            .button(
                ActionButton::new("lst-diff", icon("AllIcons.Actions.Diff", "expui/vcs/diff.svg"))
                    // `ShowLineStatusRangeDiffAction`: its own shortcuts, then Show Diff's.
                    .help(
                        jolt_ui::help_tooltip::HelpTooltip::for_action("Vcs.ShowDiffChangedLines", None, cx).shortcut(
                            jolt_ui::popup_menu::ActionShortcuts::text("Vcs.ShowDiffChangedLines", cx)
                                .or_else(|| jolt_ui::popup_menu::ActionShortcuts::text("Diff.ShowDiff", cx)),
                        ),
                    )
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
        let commit_width = self.commit_size(cx).map_or(0., |(width, _)| width);
        let toolbar_width = toolbar.preferred_width(cx.theme()) + commit_width + BORDER_INSETS.1 + BORDER_INSETS.3 + 2.;
        let fragment = self.fragment().cloned();
        let has_fragment = fragment.is_some();
        let (width, height) = self.size(cx);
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
                        .children(commit_field),
                ),
            )
            .children(fragment.map(|fragment| {
                div()
                    .id("lst-fragment")
                    .occlude()
                    .flex_1()
                    .border_1()
                    .border_color(border)
                    .bg(fragment_background)
                    .min_h_0()
                    .p(px(FRAGMENT_INSET))
                    .child(fragment)
            }))
    }
}

use gpui::prelude::FluentBuilder as _;
