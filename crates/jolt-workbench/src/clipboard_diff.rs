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
    /// A change's revisions (`ChangeDiffRequestProducer.createRequest`): `title` and each side's
    /// title, and their text. When `editor` shows the right side's file, the comparison follows
    /// its document and the arrows change it; a revision can't be changed.
    pub fn change(
        title: String,
        [left_title, right_title]: [String; 2],
        [left, right]: [String; 2],
        editor: Option<&gpui::Entity<jolt_editor::Editor>>,
        chain: (usize, usize),
        cx: &mut Context<Self>,
    ) -> Self {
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

    fn step(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(data) = &self.data else { return };
        if data.changes.is_empty() {
            return;
        }
        let n = data.changes.len();
        self.selected = (self.selected + if next { 1 } else { n - 1 }) % n;
        self.scroll.scroll_to_item(data.changes[self.selected], ScrollStrategy::Center);
        cx.notify();
    }
}

impl Render for ClipboardDiff {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = jolt_ui::current_theme::editor::background(theme);
        let fg = jolt_ui::current_theme::editor::foreground(theme);
        let divider = theme.color_or("Separator.separatorColor", 0x33353B);
        let status = match self.data.as_ref().map(|d| d.changes.len()) {
            None => "Computing differences…".to_string(),
            Some(0) => "Contents are identical".to_string(),
            Some(1) => "1 difference".to_string(),
            Some(n) => format!("{n} differences"),
        };
        let status = if self.stale { "Editor changed. Reopen comparison.".to_owned() } else { status };
        let disabled = self.data.as_ref().is_none_or(|d| d.changes.is_empty());
        let toolbar = ActionToolbar::new("diff-nav")
            .button(
                ActionButton::new("previous", "expui/general/up.svg")
                    .action("PreviousDiff", None)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .button(
                ActionButton::new("next", "expui/general/down.svg")
                    .action("NextDiff", None)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            );
        // `DiffRequestProcessor.getNavigationActions`: Compare Previous File, the files counter
        // (`DiffFilesCounterAction`) and Compare Next File, for a chain of changes.
        let toolbar = match self.chain {
            Some((index, count)) => {
                let back = jolt_icons::action_icon("AllIcons.Actions.Back").unwrap_or("expui/general/left.svg");
                let forward = jolt_icons::action_icon("AllIcons.Actions.Forward").unwrap_or("expui/general/right.svg");
                // DiffBundle `diff.files.count.progress`.
                let counter: SharedString = match count {
                    0 => "No files".into(),
                    1 => "1 file".into(),
                    _ => format!("{}/{count} files", index + 1).into(),
                };
                // `ToolbarLabelAction`: `JBUI.Fonts.label()` inside `JBUI.Borders.empty(0, 6, 0, 5)`.
                let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
                let width = f32::from(jolt_ui::text_metrics::java_string_width(&counter, &font, theme.ui_font_size, window)) + 6. + 5.;
                let color = if count > 0 { fg } else { theme.color_or("Label.disabledForeground", 0x6F737A) };
                toolbar
                    .separator()
                    .button(
                        ActionButton::new("previous-file", back)
                            .action("Diff.PrevChange", None)
                            .disabled(index == 0)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(GoToChange(index - 1)))),
                    )
                    .custom(width, move |_, _| {
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .pl(px(6.))
                            .pr(px(5.))
                            .text_color(color)
                            .child(counter.clone())
                            .into_any_element()
                    })
                    .button(
                        ActionButton::new("next-file", forward)
                            .action("Diff.NextChange", None)
                            .disabled(index + 1 >= count)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(GoToChange(index + 1)))),
                    )
            }
            None => toolbar,
        };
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .pr(px(jolt_ui::action_toolbar::INSET_X))
                    .bg(theme.color_or("Panel.background", 0x26282C))
                    .child(div().flex_1().child(toolbar))
                    .child(status),
            )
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
