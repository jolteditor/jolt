// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/UpdateOrStatusOptionsDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/UpdateOptionsDialog.kt
// - plugins/git4idea/backend/src/update/GitUpdateOptionsPanel.kt
// - plugins/git4idea/backend/src/update/GitUpdateOptionsDialog.kt

//! Update Project (`CommonUpdateProjectAction`): the Update Project dialog (`GitUpdateOptionsDialog`)
//! picks how to update, unless told not to show again; then the update runs.

use gpui::{Context, IntoElement, ParentElement, Render, Size, Styled, Window, div, px, size};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form_layout::{Cell, Row, layout};

use crate::update_process::UpdateMethod;

/// `GitUpdateOptionsPanel`'s border (`JBUI.Borders.empty(8, 8, 2, 8)`).
const PANEL_TOP: f32 = 8.;
const PANEL_SIDE: f32 = 8.;
const PANEL_BOTTOM: f32 = 2.;
/// `UpdateOrStatusOptionsDialog`: a 10 pixel strut under a single VCS's panel.
const STRUT: f32 = 10.;

/// `UpdateMethod.getMethodPresentation`'s descriptions, the radio buttons' texts.
const MERGE_TEXT: &str = "\u{1B}Merge incoming changes into the current branch";
const REBASE_TEXT: &str = "\u{1B}Rebase the current branch on top of incoming changes";

/// The dialog's panel (`GitUpdateOptionsPanel`): the update methods as radio buttons.
pub(crate) struct UpdateProjectDialog {
    method: UpdateMethod,
}

impl UpdateProjectDialog {
    pub fn new(method: UpdateMethod) -> Self {
        Self { method }
    }

    pub fn method(&self) -> UpdateMethod {
        self.method
    }

    fn rows(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let group = RadioGroup::default();
        [(UpdateMethod::Merge, MERGE_TEXT, "update-merge"), (UpdateMethod::Rebase, REBASE_TEXT, "update-rebase")]
            .into_iter()
            .map(|(method, text, id)| {
                let width = CheckBox::width(text, window, cx);
                let dialog = cx.weak_entity();
                let radio = CheckBox::radio(id, text, self.method == method).in_group(&group).on_toggle(move |_, _, cx| {
                    dialog
                        .update(cx, |dialog, cx| {
                            dialog.method = method;
                            cx.notify();
                        })
                        .ok();
                });
                Row::new(vec![Cell::checkbox(radio, width)])
            })
            .collect()
    }

    /// The panel inside its border, and the strut under it.
    pub fn preferred_size(&self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let (_, width, height) = layout(self.rows(window, cx), None, window, cx);
        size(PANEL_SIDE + width + PANEL_SIDE, PANEL_TOP + height + PANEL_BOTTOM + STRUT)
    }
}

impl Render for UpdateProjectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (form, _, _) = layout(self.rows(window, cx), None, window, cx);
        div().size_full().pt(px(PANEL_TOP)).px(px(PANEL_SIDE)).child(form)
    }
}

/// `GitUpdateOptionsDialog.askForConfirmation`'s message.
pub(crate) fn reset_confirmation(branch: &str, upstream: &str) -> String {
    format!("Do you want to reset local branch {branch} to {upstream}? Local commits will be dropped")
}
