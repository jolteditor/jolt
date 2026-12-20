// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/actions/CompareClipboardWithSelectionAction.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewerHighlighters.kt
// - platform/diff-impl/src/com/intellij/diff/util/TextDiffTypeFactory.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffDrawUtil.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/DiffSplitter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/ChangeDiffRequestProducer.java
// - platform/diff-impl/src/com/intellij/diff/impl/DiffRequestProcessor.java (getNavigationActions)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/DiffFilesCounterAction.kt
// - platform/diff-impl/src/com/intellij/diff/impl/ui/DiffHeaderToolbarPanel.kt
// - platform/diff-impl/src/com/intellij/diff/impl/ui/DiffHeaderToolbarUtil.kt
// - platform/diff-impl/src/com/intellij/diff/impl/ui/DiffToolChooser.kt
// - platform/diff-impl/src/com/intellij/diff/tools/util/StatusPanel.java
// - platform/diff-impl/src/com/intellij/diff/actions/impl/OpenInEditorAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/LocalTrackerDiffUtil.kt (getStatusText)
// - platform/util/ui/src/com/intellij/ui/paint/RectanglePainter2D.java

//! A snapshot comparison. Aligned rows give the two sides a shared scroll position.
use gpui::{Context, SharedString, Window, div, prelude::*, px};
use jolt_ui::{
    ActionButton, ActiveTheme,
    action_toolbar::ActionToolbar,
    uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list},
};
use similar::{DiffTag, TextDiff};
use std::sync::Arc;

struct Row {
    sides: [Option<usize>; 2],
    kind: DiffTag,
}

struct Comparison {
    text: [String; 2],
    offsets: [Vec<usize>; 2],
    rows: Vec<Row>,
    changes: Vec<usize>,
    hunks: Vec<[std::ops::Range<usize>; 2]>,
}

impl Comparison {
    fn new(left: String, right: String) -> Self {
        let text = [left, right].map(|s| s.replace("\r\n", "\n").replace('\r', "\n"));
        let offsets = text.each_ref().map(|s| std::iter::once(0).chain(s.match_indices('\n').map(|(i, _)| i + 1)).collect());
        let mut rows = Vec::new();
        let mut changes = Vec::new();
        let mut hunks = Vec::new();
        let diff = TextDiff::configure().timeout(std::time::Duration::from_secs(1)).diff_lines(&text[0], &text[1]);
        for op in diff.ops() {
            let kind = op.tag();
            if kind != DiffTag::Equal {
                changes.push(rows.len());
                hunks.push([op.old_range(), op.new_range()]);
            }
            let ranges = [op.old_range(), op.new_range()];
            for i in 0..ranges[0].len().max(ranges[1].len()) {
                rows.push(Row { sides: ranges.each_ref().map(|range| (i < range.len()).then_some(range.start + i)), kind });
            }
        }
        Self { text, offsets, rows, changes, hunks }
    }
    fn patched(&self, index: usize, to: usize) -> String {
        let h = &self.hunks[index];
        let range = |s: usize| {
            let at = |n| self.offsets[s].get(n).copied().unwrap_or(self.text[s].len());
            at(h[s].start)..at(h[s].end)
        };
        let mut text = self.text[to].clone();
        text.replace_range(range(to), &self.text[1 - to][range(1 - to)]);
        text
    }

    fn line(&self, side: usize, i: usize) -> &str {
        let offsets = &self.offsets[side];
        let end = offsets.get(i + 1).copied().unwrap_or(self.text[side].len());
        &self.text[side][offsets[i]..end]
    }
}

/// Emitted to show another change of the comparison's chain (`Diff.PrevChange`, `Diff.NextChange`).
pub(super) struct GoToChange(pub usize);

impl gpui::EventEmitter<GoToChange> for ClipboardDiff {}

/// Where a change's comparison sits in its chain, and what of it the header shows.
pub(super) struct ChainPlace {
    /// The shown change's index and the chain's length.
    pub chain: (usize, usize),
    /// The files counter's place and count (`change_diff::counter`).
    pub counter: (usize, usize),
    /// The right side's file in the work tree, which Jump to Source opens.
    pub source_path: Option<std::path::PathBuf>,
    /// Whether the commit includes the change, for the Commit view's changes.
    pub included: Option<bool>,
}

/// Emitted to open the right side's file at a line (`Diff.OpenInEditor`).
pub(super) struct JumpToSource(pub std::path::PathBuf, pub usize);

impl gpui::EventEmitter<JumpToSource> for ClipboardDiff {}

pub(super) struct ClipboardDiff {
    pub title: SharedString,
    /// The shown change's place in its chain and the chain's length (`DiffRequestChain`).
    chain: Option<(usize, usize)>,
    left: String,
    source: Option<(gpui::WeakEntity<jolt_editor::Editor>, Arc<jolt_editor::Document>)>,
    right: String,
    /// The editor the right side shows, which the left side's arrows change; none for a revision.
    target: Option<gpui::WeakEntity<jolt_editor::Editor>>,
    snapshot: Option<Arc<jolt_editor::Document>>,
    /// Whether the right side's arrows may change the left side: the clipboard's scratch text
    /// or a compared file, not a revision.
    left_editable: bool,
    span: std::ops::Range<usize>,
    can_apply: bool,
    stale: bool,
    data: Option<Arc<Comparison>>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// The right side's file, which Jump to Source opens (its content's navigatable); none for a
    /// revision.
    source_path: Option<std::path::PathBuf>,
    /// Whether the change is included into the commit, for a local change the commit view shows
    /// (`LocalChangeListDiffRequest`): all its differences are, or none.
    included: Option<bool>,
    /// The files counter's place and count: the shown change's group in the chain.
    counter: Option<(usize, usize)>,
    /// Whether Next (true) or Previous Difference was pressed at the file's edge, so that the
    /// next press moves to that file (`DiffIterationState`).
    crossing: Option<bool>,
}

impl ClipboardDiff {
    pub fn new(name: &str, path: &std::path::Path, editor: &gpui::Entity<jolt_editor::Editor>, cx: &mut Context<Self>) -> Self {
        let left = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        Self::build(name, path, editor, left, "From clipboard".into(), None, cx)
    }
    pub fn files(
        path: &std::path::Path,
        editor: &gpui::Entity<jolt_editor::Editor>,
        other: &std::path::Path,
        source: &gpui::Entity<jolt_editor::Editor>,
        cx: &mut Context<Self>,
    ) -> Self {
        let left = source.read(cx).text();
        let mut diff = Self::build(
            &path.file_name().unwrap_or_default().to_string_lossy(),
            path,
            editor,
            left,
            other.display().to_string(),
            Some((source.downgrade(), source.read(cx).document().clone())),
            cx,
        );
        diff.title = format!(
            "{} vs {}",
            other.file_name().unwrap_or_default().to_string_lossy(),
            path.file_name().unwrap_or_default().to_string_lossy()
        )
        .into();
        diff
    }
    /// A `SimpleDiffRequest` of `left` and the document `editor` shows, in a panel of its own
    /// (`DiffRequestPanel`): nothing to step to, and no source to jump to.
    pub fn request(
        title: String,
        titles: [String; 2],
        left: String,
        editor: &gpui::Entity<jolt_editor::Editor>,
        cx: &mut Context<Self>,
    ) -> Self {
        let place = ChainPlace { chain: (0, 1), counter: (0, 1), source_path: None, included: None };
        let mut diff = Self::change(title, titles, [left, String::new()], Some(editor), place, cx);
        diff.chain = None;
        diff.counter = None;
        diff
    }

    /// A change's revisions (`ChangeDiffRequestProducer.createRequest`): `title` and each side's
    /// title, and their text. When `editor` shows the right side's file, the comparison follows
    /// its document and the arrows change it; a revision can't be changed.
    pub fn change(
        title: String,
        [left_title, right_title]: [String; 2],
        [left, right]: [String; 2],
        editor: Option<&gpui::Entity<jolt_editor::Editor>>,
        place: ChainPlace,
        cx: &mut Context<Self>,
    ) -> Self {
        let ChainPlace { chain, counter, source_path, included } = place;
        let (target, snapshot, right, span) = match editor {
            Some(editor) => {
                let document = editor.read(cx).document().clone();
                let span = 0..document.len_chars();
                (Some(editor.downgrade()), Some(document), editor.read(cx).text(), span)
            }
            None => (None, None, right, 0..0),
        };
        let task = cx.background_spawn(async move { Comparison::new(left, right) });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            this.update(cx, |this, cx| {
                // `SimpleDiffViewer` scrolls to the first change when it opens.
                if let Some(&row) = data.changes.first() {
                    this.scroll.scroll_to_item(row, ScrollStrategy::Center);
                }
                this.data = Some(Arc::new(data));
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            title: crate::change_diff::tab_title(&title).into(),
            chain: Some(chain),
            left: left_title,
            source: None,
            right: right_title,
            can_apply: target.is_some(),
            target,
            snapshot,
            left_editable: false,
            span,
            stale: false,
            data: None,
            selected: 0,
            scroll: Default::default(),
            source_path,
            included,
            counter: Some(counter),
            crossing: None,
        }
    }

    fn build(
        name: &str,
        path: &std::path::Path,
        editor: &gpui::Entity<jolt_editor::Editor>,
        left: String,
        label: String,
        source: Option<(gpui::WeakEntity<jolt_editor::Editor>, Arc<jolt_editor::Document>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = Some(editor.downgrade());
        let editor = editor.read(cx);
        let snapshot = editor.document().clone();
        let mut span = editor
            .selection()
            .map(|(a, b)| snapshot.char_index(a.line, a.column)..snapshot.char_index(b.line, b.column))
            .unwrap_or(0..snapshot.len_chars());
        let can_apply = (!editor.column_mode() && !editor.multiple_carets()) || !editor.has_selection();
        let selection = if source.is_some() {
            span = 0..snapshot.len_chars();
            None
        } else {
            editor.selected_text()
        };
        let first = editor.selection().map_or(0, |(start, _)| start.line);
        let line = editor.caret().line.saturating_sub(first);
        let prefix = if selection.is_some() { "Selection from " } else { "" };
        let right = selection.unwrap_or_else(|| editor.text());
        let task = cx.background_spawn(async move { Comparison::new(left, right) });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            this.update(cx, |this, cx| {
                let index = data.rows.iter().position(|r| r.sides[1] == Some(line)).unwrap_or_default();
                this.selected = data.changes.partition_point(|&row| row < index).min(data.changes.len().saturating_sub(1));
                this.scroll.scroll_to_item(index, ScrollStrategy::Center);
                this.data = Some(Arc::new(data));
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            left: label,
            source,
            target,
            snapshot: Some(snapshot),
            left_editable: true,
            span,
            can_apply,
            stale: false,
            chain: None,
            title: format!("Clipboard vs {name}").into(),
            right: format!("{prefix}{name} ({})", path.parent().unwrap_or(path).display()),
            data: None,
            selected: 0,
            scroll: Default::default(),
            source_path: Some(path.to_path_buf()),
            included: None,
            counter: None,
            crossing: None,
        }
    }

    // SimpleDiffViewer.replaceChange: copy one changed range from the opposite side.
    // The left document is the comparison scratch buffer, not the system clipboard.
    fn apply(&mut self, index: usize, to: usize, cx: &mut Context<Self>) {
        let Some(data) = self.data.as_ref() else { return };
        let mut sides = data.text.clone();
        sides[to] = data.patched(index, to);
        if let Some((left, snapshot)) = &mut self.source {
            let target_current = match (&self.target, &self.snapshot) {
                (Some(target), Some(current)) => target.upgrade().is_some_and(|ed| Arc::ptr_eq(ed.read(cx).document(), current)),
                _ => true,
            };
            if !left.upgrade().is_some_and(|ed| Arc::ptr_eq(ed.read(cx).document(), snapshot)) || !target_current {
                self.stale = true;
                cx.notify();
                return;
            }
            if to == 0 {
                let _ = left.update(cx, |ed, cx| {
                    ed.replace_range(0, snapshot.len_chars(), &sides[0], cx);
                    *snapshot = ed.document().clone();
                });
            }
        }
        if to == 0 && !self.left_editable {
            return;
        }
        if to == 1 {
            let (Some(target), Some(current)) = (self.target.clone(), self.snapshot.clone()) else { return };
            if !self.can_apply {
                return;
            }
            let result = target
                .update(cx, |editor, cx| {
                    if !Arc::ptr_eq(editor.document(), &current) {
                        return false;
                    }
                    let original = current.text(self.span.start, self.span.end);
                    let value = if original.contains("\r\n") { sides[1].replace('\n', "\r\n") } else { sides[1].clone() };
                    // Narrow to the hunk so markers elsewhere in a large file survive.
                    let prefix = original.chars().zip(value.chars()).take_while(|(a, b)| a == b).count();
                    let suffix = original
                        .chars()
                        .rev()
                        .zip(value.chars().rev())
                        .take_while(|(a, b)| a == b)
                        .count()
                        .min((self.span.len().min(value.chars().count())).saturating_sub(prefix));
                    let len = value.chars().count();
                    let insert: String = value.chars().skip(prefix).take(len - prefix - suffix).collect();
                    editor.replace_range(self.span.start + prefix, self.span.end - suffix, &insert, cx);
                    self.span.end = self.span.start + len;
                    self.snapshot = Some(editor.document().clone());
                    true
                })
                .unwrap_or(false);
            if !result {
                self.stale = true;
                cx.notify();
                return;
            }
        }
        let [left, right] = sides;
        self.data = None;
        cx.notify();
        let task = cx.background_spawn(async move { Comparison::new(left, right) });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            this.update(cx, |this, cx| {
                this.selected = index.min(data.changes.len().saturating_sub(1));
                this.data = Some(Arc::new(data));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `PrevNextDifferenceIterableBase.canGoNext`/`canGoPrev` from the selected change, which
    /// stands for the caret (the viewer puts it on the first change when it opens).
    fn can_step_in_file(&self, next: bool) -> bool {
        let Some(data) = &self.data else { return false };
        if next { self.selected + 1 < data.changes.len() } else { self.selected > 0 && !data.changes.is_empty() }
    }

    /// The chain's previous or next file (`PREV_NEXT_FILE_ITERABLE`), which Previous and Next
    /// Difference move to past the file's last change (`isGoToNextFileOnNextDifference`, on by
    /// default).
    fn can_step_file(&self, next: bool) -> bool {
        self.chain.is_some_and(|(index, count)| if next { index + 1 < count } else { index > 0 })
    }

    /// `DiffDifferenceNavigationAction.update`.
    fn can_step(&self, next: bool) -> bool {
        self.can_step_in_file(next) || self.can_step_file(next)
    }

    /// `DiffDifferenceNavigationAction.actionPerformed`: to the next or previous change; past the
    /// last one, the first press only arms the move to the next file (`prepareGoNext`, whose
    /// "Press again" hint isn't ported) and the second makes it.
    fn step(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.can_step_in_file(next) {
            let Some(data) = &self.data else { return };
            self.selected = if next { self.selected + 1 } else { self.selected - 1 };
            self.scroll.scroll_to_item(data.changes[self.selected], ScrollStrategy::Center);
            self.crossing = None;
            cx.notify();
            return;
        }
        let Some((index, _)) = self.chain.filter(|_| self.can_step_file(next)) else { return };
        if self.crossing == Some(next) {
            self.crossing = None;
            cx.emit(GoToChange(if next { index + 1 } else { index - 1 }));
        } else {
            self.crossing = Some(next);
        }
    }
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
    /// The right side's line Jump to Source opens: the selected change's first, or the first line.
    fn source_line(&self) -> usize {
        self.data
            .as_ref()
            .and_then(|data| {
                let first = *data.changes.get(self.selected)?;
                data.rows[first..].iter().find_map(|row| row.sides[1])
            })
            .unwrap_or(0)
    }

    /// `SimpleDiffViewer.getStatusTextMessage`: `DiffUtil.getStatusText`, or for a local change
    /// with commit inclusion `LocalTrackerDiffUtil.getStatusText`, which adds how many are
    /// included when not all are.
    fn status_text(&self, cx: &gpui::App) -> Option<String> {
        if self.stale {
            return Some("Editor changed. Reopen comparison.".to_owned());
        }
        let total = self.data.as_ref()?.changes.len();
        let count = total.to_string();
        let message = |key: &str, arg: &str| {
            jolt_ui::popup_menu::ActionTexts::message("messages.DiffBundle", key, &[arg], cx)
                .map(|text| text.to_string())
                .unwrap_or_default()
        };
        let mut text = message("diff.count.differences.status.text", &count);
        if let Some(included) = self.included {
            let included = if included { total } else { 0 };
            if included != total {
                text += &message("diff.included.count.differences.status.text", &included.to_string());
            }
        }
        Some(text)
    }

    /// The header (`DiffHeaderToolbarPanel`): in Islands themes an island (`DiffToolbarIslandPanelUI`),
    /// otherwise a plain panel; inside it one row (`DiffHeaderToolbarUtil.createLayoutPanel`) of the
    /// toolbar at the left, then at the right the status, the tool chooser and the right toolbar,
    /// `HEADER_GAP` apart between their visual bounds.
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        use jolt_ui::action_toolbar::{HEIGHT as TOOLBAR_HEIGHT, INSET_X, INSET_Y};
        use jolt_ui::help_tooltip::HelpTooltip;
        use jolt_ui::segmented_button::{Segment, SegmentedButton};
        let theme = cx.theme();
        let islands = theme.defaults().string("Diff.HeaderToolbarPanelUI").is_some_and(|ui| ui.ends_with("DiffToolbarIslandPanelUI"));
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let ui_size = theme.ui_font_size;
        let text = |key: &str| jolt_ui::popup_menu::ActionTexts::message("messages.DiffBundle", key, &[], cx).unwrap_or_default();

        // `DiffRequestProcessor.getNavigationActions`, then the viewer's actions.
        let mut toolbar = ActionToolbar::new("diff-nav")
            .button(
                ActionButton::new("previous", "expui/general/up.svg")
                    .action("PreviousDiff", None)
                    .disabled(!self.can_step(false))
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .button(
                ActionButton::new("next", "expui/general/down.svg")
                    .action("NextDiff", None)
                    .disabled(!self.can_step(true))
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .separator();
        // `OpenInEditorAction`: the text, icon and shortcut of Jump to Source (`EditSource`);
        // shown but disabled with nothing to navigate to.
        let jump = jolt_icons::action_icon("AllIcons.Actions.EditSource").unwrap_or("expui/general/edit.svg");
        let source = self.source_path.clone();
        toolbar = toolbar
            .button(ActionButton::new("open-in-editor", jump).action("EditSource", None).disabled(source.is_none()).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(path) = source.clone() {
                        cx.emit(JumpToSource(path, this.source_line()));
                    }
                },
            )))
            .separator();
        // Compare Previous File, the Go to Changed File link (`PresentableGoToChangePopupAction`)
        // and Compare Next File, for a chain of changes. The link counts the change's group and
        // is enabled when it holds several files; its popup isn't ported.
        if let Some((index, count)) = self.chain {
            let back = jolt_icons::action_icon("AllIcons.Actions.Back").unwrap_or("expui/general/left.svg");
            let forward = jolt_icons::action_icon("AllIcons.Actions.Forward").unwrap_or("expui/general/right.svg");
            let (position, files) = self.counter.unwrap_or((index, count));
            // DiffBundle `diff.files.count.progress` (`DiffFilesCounterState.text`).
            let counter: SharedString = jolt_ui::popup_menu::ActionTexts::message(
                "messages.DiffBundle",
                "diff.files.count.progress",
                &[&files.to_string(), &(position + 1).to_string()],
                cx,
            )
            .unwrap_or_default();
            // `AnActionLink` (`DefaultLinkButtonUI`): the label font, a pixel of focus insets each
            // side, `Link.activeForeground` or `Link.disabledForeground`.
            let width = f32::from(jolt_ui::text_metrics::java_string_width(&counter, &font, ui_size, window)) + 2.;
            let enabled = files > 1;
            let color = if enabled {
                theme.color_or("Link.activeForeground", 0x548AF7)
            } else {
                theme.color_chain(&["Link.disabledForeground", "Label.disabledForeground"], 0x6F737A)
            };
            toolbar = toolbar
                .button(
                    ActionButton::new("previous-file", back)
                        .action("Diff.PrevChange", None)
                        .disabled(index == 0)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GoToChange(index - 1)))),
                )
                .custom(width, move |_, _| {
                    let link = div().relative().h_full().flex().items_center().pl(px(1.)).text_color(color).child(counter.clone());
                    if enabled { jolt_ui::unported::Unported::unported(link) } else { link }.into_any_element()
                })
                .button(
                    ActionButton::new("next-file", forward)
                        .action("Diff.NextChange", None)
                        .disabled(index + 1 >= count)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GoToChange(index + 1)))),
                )
                .separator();
        }
        // `SimpleDiffViewer.createToolbarActions`: `ToggleExpandByDefaultAction`, unselected while
        // unchanged fragments are expanded (the default); folding isn't ported.
        let collapse = jolt_icons::action_icon("AllIcons.Actions.Collapseall").unwrap_or("expui/general/collapseAll.svg");
        toolbar = toolbar.button(
            ActionButton::new("collapse-unchanged", collapse).help(HelpTooltip::new(text("collapse.unchanged.fragments"))).unported(),
        );
        let toolbar_width = toolbar.preferred_width();

        // The right toolbar: the editor settings group (`SetEditorSettingsActionGroup`), a popup
        // group, so its button carries the drop-down mark.
        let gear = jolt_icons::action_icon("AllIcons.General.GearPlain").unwrap_or("expui/general/settings.svg");
        let right_toolbar = ActionToolbar::new("diff-settings")
            .button(ActionButton::new("diff-settings", gear).dropdown(true).help(HelpTooltip::new(text("editor.settings"))).unported());
        let right_width = right_toolbar.preferred_width();

        // The tool chooser (`DiffToolChooser.createComponent`): the side-by-side viewer, and the
        // unified one, which isn't ported.
        let segments = vec![
            Segment {
                icon: "expui/diff/sideBySide.svg".into(),
                help: Some(HelpTooltip::new(text("side.by.side.viewer"))),
                on_select: None,
                unported: false,
            },
            Segment {
                icon: "expui/diff/unified.svg".into(),
                help: Some(HelpTooltip::new(text("unified.viewer"))),
                on_select: None,
                unported: true,
            },
        ];
        let (chooser_width, chooser_height) = SegmentedButton::size(segments.len(), cx);
        let chooser_padding = SegmentedButton::VISUAL_PADDING;

        let status = self.status_text(cx);
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, ui_size, gpui::FontWeight::NORMAL, cx);
        let status_height = metrics.height as f32;
        let status_width = status
            .as_ref()
            .map_or(0., |text| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, ui_size, window)) + 2. * STATUS_INSET);

        // The row's cells as (visual height, top padding): the toolbars' insets and the chooser's
        // `VISUAL_PADDINGS` are left out of their visual bounds. The grid's outside gaps
        // (`GridImpl.calculateOutsideGaps`, then `getOutsideGaps` with the panel's insets
        // `empty(0, 1)`) are how far the cells reach past the row, centered in its preferred height.
        let toolbar_visual = TOOLBAR_HEIGHT - 2. * INSET_Y;
        let chooser_visual = chooser_height - 2. * chooser_padding;
        let row_preferred = toolbar_visual.max(chooser_visual).max(status_height);
        let centered = |visual: f32, row: f32| ((row - visual) / 2.).floor();
        let outside_top = (INSET_Y - centered(toolbar_visual, row_preferred))
            .max(chooser_padding - centered(chooser_visual, row_preferred))
            .max(-centered(status_height, row_preferred))
            .max(0.);
        let outside_x = INSET_X.max(chooser_padding).max(1.);
        let panel_height = if islands { ISLAND_HEIGHT } else { row_preferred + 2. * outside_top };
        let (panel_top, panel_side) = if islands { ISLAND_INSETS } else { (0., 0.) };
        // The row takes the panel's height (`resizableRow`); each cell is centered in it.
        let row_height = panel_height - 2. * outside_top;
        let top = |visual: f32, padding: f32| panel_top + outside_top + centered(visual, row_height) - padding;
        // From the panel's right edge: the right toolbar, then the chooser and the status, each
        // `HEADER_GAP` from the next one's visual bounds.
        let right_visual_left = outside_x + (right_width - 2. * INSET_X);
        let chooser_right = right_visual_left + HEADER_GAP - chooser_padding;
        let status_right = chooser_right + chooser_width - chooser_padding + HEADER_GAP;
        let left = panel_side + outside_x - INSET_X;

        let island = islands.then(|| {
            let fill = theme.color_or("Editor.SearchField.background", 0x2B2D30);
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
        let chooser = SegmentedButton::new("diff-tool-chooser", segments, Some(0));
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(panel_top + panel_height))
            .when(!islands, |d| d.bg(theme.color_or("Panel.background", 0x2B2D30)))
            .children(island)
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top(toolbar_visual, INSET_Y)))
                    .w(px(toolbar_width))
                    .right(px(panel_side + status_right + status_width + HEADER_GAP))
                    .overflow_hidden()
                    .child(toolbar),
            )
            .children(status.map(|status| {
                div()
                    .absolute()
                    .right(px(panel_side + status_right))
                    .top(px(top(status_height, 0.)))
                    .h(px(status_height))
                    .px(px(STATUS_INSET))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
                    .child(status)
            }))
            .child(div().absolute().right(px(panel_side + chooser_right)).top(px(top(chooser_visual, chooser_padding))).child(chooser))
            .child(div().absolute().right(px(panel_side)).top(px(top(toolbar_visual, INSET_Y))).w(px(right_width)).child(right_toolbar))
            .into_any_element()
    }
}

impl Render for ClipboardDiff {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(window, cx);
        let theme = cx.theme();
        let background = jolt_ui::current_theme::editor::background(theme);
        let fg = jolt_ui::current_theme::editor::foreground(theme);
        let divider = theme.color_or("Separator.separatorColor", 0x33353B);
        let owner = cx.entity().downgrade();
        let can_apply = self.can_apply && !self.stale;
        // SimpleDiffViewer shows a change's arrow only toward a side that can be edited.
        let editable = [self.left_editable, self.target.is_some()];
        let rows = self.data.clone().map(|data| {
            uniform_list("diff-rows", data.rows.len(), move |range, _, cx| {
                let t = cx.theme();
                let metrics = jolt_editor::metrics::EditorMetrics::new(
                    &t.editor_font_family,
                    t.editor_font_size,
                    t.editor_line_spacing.unwrap_or(jolt_editor::metrics::DEFAULT_LINE_SPACING),
                    cx,
                );
                let muted = t.scheme_color("LINE_NUMBERS_COLOR").unwrap_or(fg);
                let digits = data.offsets.iter().map(|o| o.len().to_string().len()).max().unwrap_or(1);
                let gutter = px((digits + 2) as f32 * metrics.space_width);
                range
                    .map(|idx| {
                        let row = &data.rows[idx];
                        let key = match row.kind {
                            DiffTag::Insert => "DIFF_INSERTED",
                            DiffTag::Delete => "DIFF_DELETED",
                            DiffTag::Replace => "DIFF_MODIFIED",
                            DiffTag::Equal => "",
                        };
                        let color = t.scheme_attributes(key).and_then(|a| a.background).map(jolt_ui::hsla).unwrap_or(background);
                        // TextDiffTypeFactory.getIgnoredColor, MIDDLE_COLOR_FACTOR.
                        let fill = if row.kind == DiffTag::Replace {
                            t.scheme_attributes(key)
                                .and_then(|a| a.foreground)
                                .map(jolt_ui::hsla)
                                .unwrap_or_else(|| mix(color, background, 0.6))
                        } else {
                            color
                        };
                        let change = data.changes.binary_search(&idx).ok();
                        let owner = owner.clone();
                        let height = f32::from(metrics.line_height_px());
                        let bridge = change.map(|i| {
                            let lengths = data.hunks[i].each_ref().map(|r| r.len() as f32 * height);
                            lengths
                        });
                        div()
                            .flex()
                            .w_full()
                            .h(metrics.line_height_px())
                            .line_height(metrics.line_height_px())
                            .font(gpui::font(t.editor_font_family.clone()))
                            .text_size(t.editor_font_size)
                            .text_color(fg)
                            .children(row.sides.into_iter().enumerate().flat_map(|(side, line)| {
                                let arrow = change.filter(|_| editable[1 - side]).map(|i| {
                                    let owner = owner.clone();
                                    let icon = if side == 0 { "expui/vcs/arrowRight.svg" } else { "expui/vcs/arrowLeft.svg" };
                                    ActionButton::new(("apply-diff", idx * 2 + side), icon).disabled(side == 0 && !can_apply).on_click(
                                        move |_, _, cx| {
                                            owner.update(cx, |this, cx| this.apply(i, 1 - side, cx)).ok();
                                        },
                                    )
                                });
                                let number = line.map(|i| format!("{:>digits$}", i + 1)).unwrap_or_default();
                                let value =
                                    line.map(|i| data.line(side, i).trim_end_matches('\n').replace('\t', "    ")).unwrap_or_default();
                                let value = if row.kind == DiffTag::Replace && row.sides.iter().all(Option::is_some) {
                                    let other =
                                        data.line(1 - side, row.sides[1 - side].unwrap()).trim_end_matches('\n').replace('\t', "    ");
                                    let strong = t
                                        .scheme_attributes(if side == 0 { "DIFF_DELETED" } else { "DIFF_INSERTED" })
                                        .and_then(|a| a.background)
                                        .map(jolt_ui::hsla)
                                        .unwrap_or(color);
                                    let mut offset = 0;
                                    let mut marks = vec![];
                                    let diff =
                                        TextDiff::configure().timeout(std::time::Duration::from_millis(2)).diff_words(&other, &value);
                                    for change in diff.iter_all_changes() {
                                        if change.tag() != similar::ChangeTag::Delete {
                                            let end = offset + change.value().len();
                                            if change.tag() == similar::ChangeTag::Insert {
                                                marks.push((
                                                    offset..end,
                                                    gpui::HighlightStyle { background_color: Some(strong), ..Default::default() },
                                                ))
                                            }
                                            offset = end;
                                        }
                                    }
                                    gpui::StyledText::new(value).with_highlights(marks)
                                } else {
                                    gpui::StyledText::new(value)
                                };
                                let number_color = if row.kind == DiffTag::Equal { muted } else { fg };
                                let cell = div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .h_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .when(side == 1, |d| {
                                        d.child(div().w(px(jolt_ui::action_toolbar::BUTTON_WIDTH)).children(arrow.clone()))
                                    })
                                    .when(line.is_some(), |d| d.bg(fill))
                                    .child(div().w(gutter).flex_none().text_color(number_color).child(number))
                                    .child(
                                        div()
                                            .id(("diff-line", idx * 2 + side))
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_x_scroll()
                                            .child(div().whitespace_nowrap().child(value)),
                                    )
                                    .when(side == 0, |d| d.child(div().w(px(jolt_ui::action_toolbar::BUTTON_WIDTH)).children(arrow)));
                                std::iter::once(cell).chain((side == 0).then(|| {
                                    div()
                                        .relative()
                                        .h_full()
                                        .w(px(24.))
                                        .flex_none()
                                        .children(bridge.map(|lengths| connector(lengths, color)))
                                }))
                            }))
                    })
                    .collect()
            })
            .track_scroll(&self.scroll)
            .size_full()
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .child(header)
            .child(div().flex().border_b_1().border_color(divider).children([self.left.clone(), self.right.clone()].map(|title| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h(jolt_ui::current_theme::list::row_height(theme))
                    .flex()
                    .items_center()
                    .justify_center()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(title)
            })))
            .child(div().flex_1().min_h_0().children(rows))
    }
}

// DiffSplitter's diff.divider.width and DiffDrawUtil.makeCurvePath, CTRL_PROXIMITY_X.
fn connector([left, right]: [f32; 2], color: gpui::Hsla) -> impl IntoElement {
    use jolt_ui::java2d::{self, Segment::*};
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let x = f32::from(bounds.origin.x);
            let y = f32::from(bounds.origin.y);
            let width = f32::from(bounds.size.width);
            let path = [
                Move(x, y),
                Line(x + width, y),
                Line(x + width, y + right),
                Cubic([x + width * 0.7, y + right, x + width * 0.3, y + left, x, y + left]),
                Close,
            ];
            java2d::paint_path(&path, java2d::Paint { fill: Some(color), stroke: None, normalize: false }, bounds, window, cx);
        },
    )
    .absolute()
    .w_full()
    .h(px(left.max(right)))
}

#[test]
fn apply_both_directions() {
    let diff = Comparison::new("a\nβ\nc".into(), "a\nc".into());
    assert_eq!(diff.patched(0, 1), diff.text[0]);
    assert_eq!(diff.patched(0, 0), diff.text[1]);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn align_changes_and_keep_line_numbers() {
        let data = Comparison::new("a\r\nβ\r\nc\r\nz".into(), "a\nc\nnew\nz".into());
        assert_eq!(data.changes, [1, 3]);
        assert_eq!(data.rows[1].sides, [Some(1), None]);
        assert_eq!(data.rows[3].sides, [None, Some(2)]);
        assert_eq!(data.line(0, 1), "β\n");
        assert_eq!(data.line(1, 3), "z");
        assert!(Comparison::new("a\r\n".into(), "a\n".into()).changes.is_empty());
        assert_eq!(Comparison::new(String::new(), "abc".into()).changes, [0]);
    }
}

// TextDiffTypeFactory uses ColorUtil.mix, which interpolates channels linearly.
fn mix(from: gpui::Hsla, to: gpui::Hsla, ratio: f32) -> gpui::Hsla {
    let (a, b) = (from.to_rgb(), to.to_rgb());
    let mix = |x: f32, y: f32| x + (y - x) * ratio;
    gpui::Rgba { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: 1. }.into()
}
