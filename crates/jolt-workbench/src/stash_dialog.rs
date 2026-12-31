// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/stash/ui/GitStashDialog.kt.

//! The Stash dialog (`GitStashDialog`): the Git root and its current branch, the stash's message
//! in a commit message editor with the message history button over it, and whether to keep the
//! index and include untracked files.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, size,
};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::form_layout::{Cell, Row, layout, layout_dialog};
use jolt_util::machine_path::MachinePath;

use crate::labeled_message::LabeledMessage;
use crate::main_menu::git_message;

const ROOT_LABEL: &str = "Git \u{1B}Root:";
const BRANCH_LABEL: &str = "Current Branch:";
const MESSAGE_LABEL: &str = "\u{1B}Message:";
const KEEP_INDEX: &str = "Keep \u{1B}index";
const INCLUDE_UNTRACKED: &str = "Include \u{1B}untracked";
/// The message editor's preferred height (`preferredSize = JBUI.size(400, 60)`).
const MESSAGE_HEIGHT: f32 = 60.;

pub(crate) struct StashDialog {
    root: Entity<ComboBox>,
    branch: SharedString,
    message: Entity<LabeledMessage>,
    keep_index: bool,
    include_untracked: bool,
}

impl StashDialog {
    /// For the repository at `root` of the project at `project`.
    pub fn new(project: &MachinePath, root: &MachinePath, branch: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `GitUIUtil.setupRootChooser`: the roots by path, the current branch beside.
        let root = cx.new(|cx| {
            let mut combo = ComboBox::new(vec![root.display().to_string().into()], 0, cx);
            combo.set_simple_renderer();
            combo
        });
        let message = cx.new(|cx| LabeledMessage::new(project, MESSAGE_LABEL, "", window, cx));
        cx.observe(&message, |_, _, cx| cx.notify()).detach();
        Self { root, branch: branch.unwrap_or_default().into(), message, keep_index: false, include_untracked: false }
    }

    pub fn message(&self, cx: &App) -> String {
        self.message.read(cx).editor().read(cx).text()
    }

    pub fn keep_index(&self) -> bool {
        self.keep_index
    }

    pub fn include_untracked(&self) -> bool {
        self.include_untracked
    }

    /// `getPreferredFocusedComponent`: the message.
    pub fn focus(&self, cx: &App) -> FocusHandle {
        self.message.read(cx).focus(cx)
    }

    /// The rows, the message's label and editor filling `width`, the panel's width without its
    /// outside gaps (0 to measure the others), and the editor `message_height` tall.
    fn rows(&self, width: f32, message_height: f32, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let combo_width = self.root.read(cx).preferred_width(window, cx);
        self.root.update(cx, |combo, _| combo.set_width(combo_width));
        let this = cx.weak_entity();
        let toggle = |id: &'static str, text: &'static str, checked: bool, set: fn(&mut Self, bool)| {
            let this = this.clone();
            Cell::checkbox(
                CheckBox::new(id, text, checked).on_toggle(move |checked, _, cx| {
                    this.update(cx, |this, cx| {
                        set(this, checked);
                        cx.notify();
                    })
                    .ok();
                }),
                CheckBox::width(text, window, cx),
            )
        };
        let [message_label, message] = LabeledMessage::rows(&self.message, size(width, message_height), window, cx);
        vec![
            Row::labeled(
                ROOT_LABEL,
                vec![Cell::combo(self.root.clone(), combo_width).tooltip("stash-root-tip", git_message("common.git.root.tooltip", cx))],
            ),
            Row::labeled(
                BRANCH_LABEL,
                vec![
                    Cell::label(self.branch.clone(), window, cx)
                        .tooltip("stash-branch-tip", git_message("common.current.branch.tooltip", cx)),
                ],
            ),
            message_label,
            message,
            Row::new(vec![
                toggle("stash-keep-index", KEEP_INDEX, self.keep_index, |this, checked| this.keep_index = checked)
                    .tooltip("stash-keep-index-tip", git_message("stash.keep.index.tooltip", cx)),
                toggle("stash-include-untracked", INCLUDE_UNTRACKED, self.include_untracked, |this, checked| {
                    this.include_untracked = checked
                })
                .tooltip("stash-include-untracked-tip", git_message("stash.include.untracked.tooltip", cx)),
            ]),
        ]
    }

    /// The width the rows other than the message's make the panel.
    fn visual_width(&self, window: &Window, cx: &mut Context<Self>) -> f32 {
        layout(self.rows(0., MESSAGE_HEIGHT, window, cx), None, window, cx).1
    }

    pub fn preferred_size(&self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let width = self.visual_width(window, cx);
        let (_, width, height) = layout_dialog(self.rows(width, MESSAGE_HEIGHT, window, cx), window, cx);
        size(width, height)
    }
}

impl Render for StashDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl StashDialog {
    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        // The message's row is the resizable one, and its cell fills it.
        let preferred = self.preferred_size(window, cx);
        let width = self.visual_width(window, cx) + area.width - preferred.width;
        let (form, _, _) = layout_dialog(self.rows(width, MESSAGE_HEIGHT + area.height - preferred.height, window, cx), window, cx);
        div().size_full().child(form)
    }
}
