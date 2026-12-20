// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupPanel.java
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupActions.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerPopupService.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusTracker.kt (createToolbarActions)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/RollbackLineStatusAction.kt

//! A VCS marker's popup (`LineStatusMarkerPopupPanel`): a toolbar with the previous and next
//! change, rollback, the diff and copy, over the base's lines of the range.

use std::path::PathBuf;

use gpui::{App, Context, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window, div, px};
use jolt_editor::Editor;
use jolt_editor::line_status::LineStatusRange;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::{ActionButton, ActiveTheme as _};

/// `LineStatusMarkerPopupPanel`'s toolbar border: `JBUI.Borders.empty(3, 0)` around the toolbar,
/// then `VersionControl.MarkerPopup.borderInsets`, `JBUI.insets(3, 8, 3, 10)` in the New UI.
const TOOLBAR_PADDING_Y: f32 = 3.;
const BORDER_INSETS: (f32, f32, f32, f32) = (3., 8., 3., 10.);
/// `createEditorFragmentBorder`: a one-pixel line, then two pixels empty.
const FRAGMENT_INSET: f32 = 2.;

pub(crate) struct LineStatusPopup {
    editor: WeakEntity<Editor>,
    owner: WeakEntity<crate::editor_area::EditorArea>,
    /// The window of the editor, where the actions run.
    main: gpui::AnyWindowHandle,
    path: PathBuf,
    range: LineStatusRange,
    ranges: Vec<LineStatusRange>,
    /// The base's lines of the range.
    old: Vec<String>,
}

impl LineStatusPopup {
    pub fn new(
        editor: WeakEntity<Editor>,
        owner: WeakEntity<crate::editor_area::EditorArea>,
        main: gpui::AnyWindowHandle,
        path: PathBuf,
        range: LineStatusRange,
        ranges: Vec<LineStatusRange>,
        base: &str,
    ) -> Self {
        let old = base.split_inclusive('\n').skip(range.vcs_line1).take(range.vcs_line2 - range.vcs_line1).map(str::to_owned).collect();
        Self { editor, owner, main, path, range, ranges, old }
    }

    /// The popup's height: the toolbar panel, and the fragment's lines inside its border.
    pub fn height(&self, cx: &App) -> f32 {
        let toolbar = jolt_ui::action_toolbar::BUTTON_HEIGHT + 2. * TOOLBAR_PADDING_Y + BORDER_INSETS.0 + BORDER_INSETS.2 + 1.;
        if self.old.is_empty() {
            toolbar + 1.
        } else {
            toolbar + self.old.len() as f32 * f32::from(Self::line_height(cx)) + 2. * (1. + FRAGMENT_INSET)
        }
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
        window.remove_window();
        let Some(editor) = editor.upgrade() else { return };
        editor.update(cx, |editor, cx| {
            let offset = editor.document().char_index(target.line1.min(editor.document().line_count() - 1), 0);
            editor.select_range(offset, offset, cx);
        });
        // The editor scrolls to the change first (`scrollAndShow`).
        self.main
            .update(cx, |_, window, _| {
                window.on_next_frame(move |window, cx| {
                    owner.update(cx, |area, cx| area.show_line_status_popup(&editor, &path, target, None, window, cx)).ok();
                });
            })
            .ok();
    }

    /// `RollbackLineStatusAction.rollback`: the range's lines become the base's again.
    fn rollback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.range;
        let old: String = self.old.concat();
        window.remove_window();
        self.editor
            .update(cx, |editor, cx| {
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
            })
            .ok();
    }

    /// `ShowLineStatusRangeDiffAction`: the file's changes in the comparison tab.
    fn show_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        let path = self.path.clone();
        let Some(repository) = jolt_git::Repository::discover(&path) else { return };
        let relative = path.strip_prefix(repository.root()).unwrap_or(&path).to_path_buf();
        let change = jolt_git::Change { path: relative, status: jolt_git::FileStatus::Modified, old_path: None };
        let request = crate::change_diff::ChangeRequest::local(repository.root(), &change, repository.head().as_deref());
        let owner = self.owner.clone();
        self.main
            .update(cx, |_, window, cx| {
                owner.update(cx, |area, cx| area.show_change_diff(vec![request], 0, window, cx)).ok();
            })
            .ok();
    }

    /// `CopyLineStatusRangeAction`: the base's lines of the range.
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        jolt_ui::clipboard::write(self.old.concat(), cx);
        window.remove_window();
    }
}

impl Render for LineStatusPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // `getBorderColor`: `VersionControl.MarkerPopup.borderColor`.
        let border = theme.color_or("VersionControl.MarkerPopup.borderColor", 0x4B4B4B);
        let toolbar_background = theme
            .color_opt("VersionControl.MarkerPopup.Toolbar.background")
            .unwrap_or_else(|| theme.color_or("Panel.background", 0x2B2D30));
        // `getEditorBackgroundColor`: the scheme's `CHANGED_LINES_POPUP`, else the editor's.
        let fragment_background =
            theme.scheme_color("CHANGED_LINES_POPUP").unwrap_or_else(|| jolt_ui::current_theme::editor::background(theme));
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
        let toolbar_width = toolbar.preferred_width() + BORDER_INSETS.1 + BORDER_INSETS.3 + 2.;
        let has_fragment = !self.old.is_empty();
        let line_height = Self::line_height(cx);
        let font = gpui::font(theme.editor_font_family.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div().flex().child(
                    div()
                        .flex_none()
                        .w(px(toolbar_width))
                        .bg(toolbar_background)
                        .border_color(border)
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .when(!has_fragment, |d| d.border_b_1())
                        .pt(px(BORDER_INSETS.0 + TOOLBAR_PADDING_Y))
                        .pb(px(BORDER_INSETS.2 + TOOLBAR_PADDING_Y))
                        .pl(px(BORDER_INSETS.1))
                        .pr(px(BORDER_INSETS.3))
                        .child(toolbar),
                ),
            )
            .when(has_fragment, |d| {
                d.child(
                    div()
                        .flex_1()
                        .border_1()
                        .border_color(border)
                        .bg(fragment_background)
                        .p(px(FRAGMENT_INSET))
                        .font(font)
                        .text_size(theme.editor_font_size)
                        .text_color(jolt_ui::current_theme::editor::foreground(theme))
                        .children(self.old.iter().map(|line| {
                            div()
                                .h(line_height)
                                .line_height(line_height)
                                .whitespace_nowrap()
                                .child(line.trim_end_matches('\n').replace('\t', "    "))
                        })),
                )
            })
    }
}

use gpui::prelude::FluentBuilder as _;
