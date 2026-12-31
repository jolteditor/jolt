// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/impl/ChangesBrowserToolWindow.kt.

//! The Changes tool window: a comparison's files, or those of a commit.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Pixels, Point, Render, SharedString, Window,
    div, prelude::*,
};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_vcs_log::LogRefs;

use crate::affected_files::{AffectedFiles, AffectedFilesOf};
use crate::change_diff::ChangeRequest;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, OPEN_PREVIEW};
use crate::commit_view::PreviewChange;
use crate::compared_changes::{ComparedChanges, Comparison};
use crate::contents::{Content, ContentManager, Contents};

#[derive(Clone)]
pub(crate) enum ChangesContentEvent {
    ContextMenu(Point<Pixels>),
    /// One of its actions, from the toolbar, the menu or the keyboard.
    Perform(SharedString),
    /// The comparison's tab is to follow the selection.
    SelectionChanged {
        from_refresh: bool,
    },
    /// A branch can't be compared (`GitShowDiffWithBranchPanel.showDiff`).
    Failed(SharedString),
    /// A link to a commit, by its hash.
    OpenCommit(String),
}

impl ChangesContentEvent {
    /// What the owner of a tree of files passes on of it.
    pub fn of_tree(event: &ChangesTreeEvent) -> Option<Self> {
        Some(match event {
            ChangesTreeEvent::Open(_) => Self::Perform("Diff.ShowDiff".into()),
            ChangesTreeEvent::Perform(id) if id == OPEN_PREVIEW => Self::Perform("Diff.ShowDiff".into()),
            ChangesTreeEvent::Perform(id) => Self::Perform(id.clone()),
            ChangesTreeEvent::SelectionChanged { from_refresh } => Self::SelectionChanged { from_refresh: *from_refresh },
            ChangesTreeEvent::ContextMenu(position) => Self::ContextMenu(*position),
            _ => return None,
        })
    }
}

/// What the window can show.
#[derive(Clone)]
pub(crate) enum ShownChanges {
    Compared(Entity<ComparedChanges>),
    Affected(Entity<AffectedFiles>),
}

impl ShownChanges {
    pub fn tree<'a>(&'a self, cx: &'a App) -> &'a Entity<ChangesTree> {
        match self {
            Self::Compared(view) => view.read(cx).tree(),
            Self::Affected(view) => view.read(cx).tree(),
        }
    }

    pub fn preview_change(&self, from_refresh: bool, cx: &App) -> PreviewChange {
        match self {
            Self::Compared(view) => view.read(cx).preview_change(from_refresh, cx),
            Self::Affected(view) => view.read(cx).preview_change(from_refresh, cx),
        }
    }
}

/// The window's content.
pub(crate) struct ChangesContent(ShownChanges);

impl EventEmitter<ChangesContentEvent> for ChangesContent {}

impl Focusable for ChangesContent {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.0 {
            ShownChanges::Compared(view) => view.focus_handle(cx),
            ShownChanges::Affected(view) => view.focus_handle(cx),
        }
    }
}

impl Render for ChangesContent {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().map(|content| match &self.0 {
            ShownChanges::Compared(view) => content.child(view.clone()),
            ShownChanges::Affected(view) => content.child(view.clone()),
        })
    }
}

pub(crate) enum ChangesWindowEvent {
    Show,
    Hide,
    Content(ShownChanges, ChangesContentEvent),
}

/// The tool window, which has one content at a time.
pub(crate) struct ChangesWindow {
    project: MachinePathBuf,
    contents: Contents<ChangesContent>,
}

impl EventEmitter<ChangesWindowEvent> for ChangesWindow {}

impl ChangesWindow {
    pub fn new(project: &MachinePath, cx: &mut App) -> Self {
        Self { project: project.to_path_buf(), contents: Contents::new(cx) }
    }

    pub fn compare(&mut self, of: Comparison, cx: &mut Context<Self>) {
        let title = of.title(cx);
        let view = cx.new(|cx| ComparedChanges::new(of, self.project.clone(), cx));
        let content = cx.new(|cx| {
            cx.subscribe(&view, |_, _, event: &ChangesContentEvent, cx| cx.emit(event.clone())).detach();
            ChangesContent(ShownChanges::Compared(view))
        });
        self.show(title, content, cx);
    }

    /// `CommitChangesViewer.showCommitChanges`, with the references of the log.
    pub fn show_files(&mut self, of: AffectedFilesOf, refs: &Arc<LogRefs>, cx: &mut Context<Self>) {
        let title = of.title(cx);
        let view = cx.new(|cx| AffectedFiles::new(of, refs, self.project.clone(), cx));
        let content = cx.new(|cx| {
            cx.subscribe(&view, |_, _, event: &ChangesContentEvent, cx| cx.emit(event.clone())).detach();
            ChangesContent(ShownChanges::Affected(view))
        });
        self.show(title, content, cx);
    }

    /// `showTab`.
    fn show(&mut self, title: SharedString, view: Entity<ChangesContent>, cx: &mut Context<Self>) {
        let events = cx.subscribe(&view, |_, view, event: &ChangesContentEvent, cx| {
            cx.emit(ChangesWindowEvent::Content(view.read(cx).0.clone(), event.clone()));
        });
        self.contents.tabs.clear();
        self.contents.push(Content { view, title, pinned: false, _events: events });
        cx.emit(ChangesWindowEvent::Show);
        cx.notify();
    }

    pub fn shown<'a>(&self, cx: &'a App) -> Option<&'a ShownChanges> {
        self.contents.selected().map(|tab| &tab.view.read(cx).0)
    }

    /// Whether the header has a line under it.
    pub fn starts_with_toolbar(&self, cx: &App) -> bool {
        match self.shown(cx) {
            Some(ShownChanges::Compared(view)) => !view.read(cx).of().is_with_branch(),
            _ => true,
        }
    }

    pub fn select_shown(&mut self, request: &ChangeRequest, cx: &mut Context<Self>) {
        match self.shown(cx).cloned() {
            Some(ShownChanges::Compared(view)) => view.update(cx, |view, cx| view.select_shown(request, cx)),
            Some(ShownChanges::Affected(view)) => view.update(cx, |view, cx| view.select_shown(request, cx)),
            None => {}
        }
    }
}

impl ContentManager for ChangesWindow {
    type View = ChangesContent;

    fn contents(&self) -> &Contents<ChangesContent> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<ChangesContent> {
        &mut self.contents
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(ChangesWindowEvent::Hide);
    }

    fn simplifies_only_tab(&self) -> bool {
        true
    }
}

impl Render for ChangesWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}
