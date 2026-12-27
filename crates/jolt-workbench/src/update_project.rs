// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/UpdateOrStatusOptionsDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/UpdateOptionsDialog.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/VcsUpdateTask.kt (handleResult)
// - plugins/git4idea/backend/src/update/GitUpdateOptionsPanel.kt
// - plugins/git4idea/backend/src/update/GitUpdateOptionsDialog.kt
// - plugins/git4idea/backend/src/update/GitUpdateSession.kt

//! Update Project (`CommonUpdateProjectAction`): the Update Project dialog (`GitUpdateOptionsDialog`)
//! picks how to update, unless told not to show again; then the update runs and reports how many
//! files and commits it brought (`GitUpdateSession.showNotification`), or that everything was up
//! to date.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px, size};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form_layout::{Cell, Row, layout};
use jolt_ui::notification_balloon::{Notification, NotificationType};

use crate::git_operations::VCS_NOTIFICATIONS;
use crate::update_process::{UpdateMethod, UpdateResult};

/// `GitUpdateOptionsPanel`'s border (`JBUI.Borders.empty(8, 8, 2, 8)`).
const PANEL_TOP: f32 = 8.;
const PANEL_SIDE: f32 = 8.;
const PANEL_BOTTOM: f32 = 2.;
/// `UpdateOrStatusOptionsDialog`: a 10 pixel strut under a single VCS's panel.
const STRUT: f32 = 10.;
/// Whether the dialog shows before an update (`VcsConfiguration.StandardOption.UPDATE`).
const SHOW_OPTIONS_KEY: &str = "vcs.update.show.options";

/// `UpdateMethod.getMethodPresentation`'s descriptions, the radio buttons' texts.
const MERGE_TEXT: &str = "\u{1B}Merge incoming changes into the current branch";
const REBASE_TEXT: &str = "\u{1B}Rebase the current branch on top of incoming changes";

/// Whether Update Project asks first (`UpdateOptionsDialog.isToBeShown`).
pub(crate) fn show_options(root: &std::path::Path) -> bool {
    jolt_settings::ProjectProperties::get(root, SHOW_OPTIONS_KEY).and_then(|value| value.as_bool()).unwrap_or(true)
}

/// `UpdateOptionsDialog.setToBeShown`, after OK.
pub(crate) fn set_show_options(root: &std::path::Path, show: bool) {
    jolt_settings::ProjectProperties::set(root, SHOW_OPTIONS_KEY, show.into());
}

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

/// `VcsUpdateTask.handleResult` with `GitUpdateSession.showNotification`: the files and commits
/// the update brought, "All files are up to date", or that it was cancelled.
pub(crate) fn finished_notification(result: UpdateResult, files: usize, commits: usize) -> Notification {
    let (title, content, kind, display_id) = if files > 0 {
        let files_text = format!("{files} {}", if files == 1 { "file" } else { "files" });
        let commits_text = format!("{commits} {}", if commits == 1 { "commit" } else { "commits" });
        let text = format!("{files_text} updated in {commits_text}");
        if result.is_success() {
            (SharedString::from(text), SharedString::default(), NotificationType::Information, "git.project.updated")
        } else {
            ("Project Partially Updated".into(), text.into(), NotificationType::Warning, "git.project.partially.updated")
        }
    } else if result.is_success() {
        (SharedString::default(), "All files are up to date".into(), NotificationType::Information, "vcs.project.update.finished")
    } else {
        (SharedString::default(), "Update canceled".into(), NotificationType::Warning, "vcs.project.update.finished")
    };
    let mut notification = Notification::new(VCS_NOTIFICATIONS, title, content, kind);
    notification.display_id = Some(display_id.into());
    notification
}

/// `GitUpdateOptionsDialog.askForConfirmation`'s message.
pub(crate) fn reset_confirmation(branch: &str, upstream: &str) -> String {
    format!("Do you want to reset local branch {branch} to {upstream}? Local commits will be dropped")
}
