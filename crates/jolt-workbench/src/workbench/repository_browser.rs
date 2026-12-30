// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/RepositoryBrowser.kt
// - plugins/git4idea/backend/src/log/GitBrowseRepoAtRevisionAction.kt

//! The Repositories tool window in the frame: showing a commit's files there, and what the window asks of the frame.

use jolt_ui::popup_menu::ContextMenu;

use super::*;
use crate::git::Repository;
use crate::repository_browser::{RepositoryBrowserEvent, RepositoryBrowsers, RepositoryBrowsersEvent};

impl Workbench {
    /// Show Repository at Revision.
    pub(super) fn browse_repository(&mut self, hash: String, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        self.repository_browsers.update(cx, |browsers, cx| browsers.browse(repository, hash, cx));
    }

    pub(super) fn repository_browsers_event(
        &mut self,
        _: &Entity<RepositoryBrowsers>,
        event: &RepositoryBrowsersEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepositoryBrowsersEvent::Show => {
                self.set_on_stripe(layout::REPOSITORIES, true);
                self.show_tool_window(layout::REPOSITORIES, window, cx);
            }
            RepositoryBrowsersEvent::Hide => {
                self.hide_tool_window(layout::REPOSITORIES, window, cx);
                self.set_on_stripe(layout::REPOSITORIES, false);
            }
            RepositoryBrowsersEvent::View(view, RepositoryBrowserEvent::Open(files)) => {
                let commit = view.read(cx).commit().clone();
                self.editors.update(cx, |editors, cx| editors.open_browsed(commit, files.clone(), window, cx));
            }
            // `ShowDiffAction.showDiffForChange`, from the first file on.
            RepositoryBrowsersEvent::View(_, RepositoryBrowserEvent::CompareWithLocal(chain)) => {
                self.editors.update(cx, |editors, cx| editors.show_change_diff(chain.clone(), 0, DiffSource::Chain, window, cx));
            }
            RepositoryBrowsersEvent::View(view, RepositoryBrowserEvent::ContextMenu(position)) => {
                let entries = view.read(cx).menu(cx);
                let view = view.clone();
                let choose = move |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                    view.update(cx, |view, cx| view.perform(&id, cx));
                };
                ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
        }
        cx.notify();
    }
}
