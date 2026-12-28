// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/push/VcsPushAction.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/VcsPushDialog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/PushController.java

//! Opens the Push dialog, and does what it was closed for.

use std::rc::Rc;
use std::sync::Arc;

use jolt_git::Repository;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, SouthAdditional};

use super::*;
use crate::push_dialog::{PushDialog, PushOutcome, PushSource};
use crate::push_operation::Push;

impl Workbench {
    /// `VcsPushAction`: the Push dialog for the project's repository, and what is checked out there.
    pub(super) fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_branch(None, window, cx);
    }

    /// The Push dialog for `source`, or else what is checked out (`GitPushBranchAction`, `VcsPushAction`). It pushes in the
    /// background (`GitPushOperation`) and reports the result (`GitPushResultNotification`).
    pub(crate) fn push_branch(&mut self, source: Option<PushSource>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root) else { return };
        // `DvcsUtil.getShortRepositoryName`: the root's path in the project, or its folder's name.
        let name = repository
            .root()
            .strip_prefix(&self.root)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
        let root = self.root.clone();
        let content = cx.new(|cx| PushDialog::new(repository.clone(), root, source, window, cx));
        let content_size = content.read(cx).preferred_size();
        let (options, acting) = (content.clone(), content.clone());
        let options = DialogOptions {
            content_border: false,
            content_min_size: Some(PushDialog::minimum_size()),
            south_additional: Some(SouthAdditional {
                width: content.read(cx).options_width(window, cx),
                height: 0.,
                render: Rc::new(move |_, cx| options.update(cx, |dialog, cx| dialog.render_options(cx))),
            }),
            buttons: vec![DialogButton::new("Cancel"), PushDialog::button(&content, cx)],
            help: Some("Vcs.Push.Dialog"),
            focus: Some(content.read(cx).focus(cx)),
            before_close: Some(Rc::new(move |result, window, cx| {
                let action = match result {
                    DialogResult::Button(1) => 0,
                    DialogResult::Option(1, option) => option + 1,
                    _ => return true,
                };
                acting.update(cx, |dialog, cx| dialog.perform(action, window, cx))
            })),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "Vcs.Push.Dialog.v2", window, cx)),
            ..DialogOptions::new(format!("Push Commits to {name}"), content.clone(), content_size)
        };
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let closed = move |_, cx: &mut App| {
            let outcome = content.update(cx, |dialog, _| dialog.take_outcome());
            let leaves = |then: fn(&mut Self, Vec<String>, &mut Window, &mut Context<Self>), branches, cx: &mut App| {
                let then = |_, window: &mut Window, cx: &mut App| {
                    workbench.update(cx, |this, cx| then(this, branches, window, cx)).ok();
                };
                handle.update(cx, then).ok();
            };
            match outcome {
                Some(PushOutcome::Push { force }) => {
                    let Some(request) = content.read(cx).request(cx) else { return };
                    Push { repository, request: Arc::new(request), force, window: handle, workbench }.start(cx);
                }
                // `openLog` and `updateProject`.
                Some(PushOutcome::ShowInLog(branches)) => leaves(Self::show_branches_in_log, branches, cx),
                Some(PushOutcome::UpdateProject) => leaves(|this, _, window, cx| this.update_project(window, cx), Vec::new(), cx),
                None => {}
            }
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    /// Shows the commits of these branches in the log. IntelliJ opens another log tab for them.
    fn show_branches_in_log(&mut self, branches: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.select_log_tab(cx);
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        self.log_view.update(cx, |log, cx| log.show_branches_only(branches, cx));
    }
}
