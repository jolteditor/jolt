// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/CacheDiffRequestProcessor.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/SingleFileDiffPreviewProcessor.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ChangeViewDiffRequestProcessor.java

//! A comparison of changes inside another view (`CacheDiffRequestProcessor`): a history's preview, or what a comparison's own window
//! shows. The project's window has the documents of the files that it compares.

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div,
};
use jolt_settings::DiffPlace;
use jolt_ui::ActiveTheme as _;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::ChangeRequest;
use crate::clipboard_diff::{ChainPlace, ClipboardDiff, CompareWithClipboard, GoToChange, JumpToSource, empty_header, message_panel};
use crate::commit_view::PreviewChange;
use crate::diff_places::DiffPlaces;
use crate::diff_viewer::Start;
use crate::editor_area::EditorArea;

/// What it goes through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The one change of a history of a file, in its tool window.
    Single,
    /// The files of a chain, in a window of its own, whose focus it takes.
    Chain,
    /// The changes of the log's tree beside it (`TreeHandlerDiffRequestProcessor`).
    Tree,
}

/// What it tells its owner.
pub(crate) enum ChangePreviewEvent {
    /// It shows a change with this title.
    Shown(SharedString),
    /// It goes on to another change of its tree.
    WentTo(Box<ChangeRequest>),
    /// A file is opened from it.
    JumpedToSource,
}

pub(crate) struct ChangePreview {
    /// The project's folder, whose window has the editors.
    root: MachinePathBuf,
    kind: Kind,
    /// The changes, and the one asked for last.
    chain: Vec<ChangeRequest>,
    index: usize,
    /// Counts what was asked for, of which the last is shown.
    load: usize,
    diff: Option<Entity<ClipboardDiff>>,
    /// The change couldn't be loaded.
    has_failed: bool,
    places: DiffPlaces,
    /// Its focus while it shows nothing.
    focus: FocusHandle,
    _subscriptions: Vec<gpui::Subscription>,
}

impl gpui::EventEmitter<ChangePreviewEvent> for ChangePreview {}

/// The editors of the project at `root`.
pub(crate) fn editors(root: &MachinePath, cx: &App) -> Option<(AnyWindowHandle, Entity<EditorArea>)> {
    let window = crate::project_window(root, cx)?;
    let editors = crate::OpenProjects::at(root, cx)?.parts.as_ref()?.editors.upgrade()?;
    Some((window, editors))
}

impl ChangePreview {
    /// One in a tool window that shows single changes (`SingleFileDiffPreviewProcessor`).
    pub(crate) fn new(root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            kind: Kind::Single,
            chain: Vec::new(),
            index: 0,
            load: 0,
            diff: None,
            has_failed: false,
            places: DiffPlaces::default(),
            focus: cx.focus_handle(),
            _subscriptions: Vec::new(),
        }
    }

    /// One that goes through the changes of `chain`, and takes the focus.
    pub(crate) fn of_chain(root: MachinePathBuf, chain: Vec<ChangeRequest>, cx: &mut Context<Self>) -> Self {
        Self { kind: Kind::Chain, chain, ..Self::new(root, cx) }
    }

    /// One that follows the changes selected in a tree beside it.
    pub(crate) fn of_tree(root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        Self { kind: Kind::Tree, ..Self::new(root, cx) }
    }

    /// Shows the change that is selected now, or stays at the one it shows if that is one of several
    /// (`ChangeViewDiffRequestProcessor.refresh`).
    pub(crate) fn follow(&mut self, change: Option<PreviewChange>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = change else { return self.clear(cx) };
        let asked = self.chain.get(self.index).cloned();
        let index = change.next_shown(asked.as_ref());
        self.chain = change.chain;
        self.index = index;
        let request = &self.chain[index];
        if let Some(diff) = self.diff.as_ref().filter(|_| self.places.shows(request)) {
            let (place, counter) = ((index, self.chain.len()), crate::change_diff::counter(&self.chain, index));
            let changes = request.change_list();
            diff.update(cx, |diff, cx| diff.set_place(place, counter, changes, cx));
            // What was asked for since isn't any more.
            self.load += 1;
        } else if asked.as_ref() != Some(request) || self.diff.is_none() {
            self.show(index, None, window, cx);
        }
    }

    /// The change it was asked for last.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> Option<&ChangeRequest> {
        self.chain.get(self.index)
    }

    /// Shows nothing.
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        self.chain.clear();
        self.load += 1;
        self.has_failed = false;
        if let Some(diff) = self.diff.take() {
            self.places.leave(&diff, cx);
        }
        self._subscriptions.clear();
        cx.notify();
    }

    /// Shows a single change, or nothing (`updatePreview`).
    pub(crate) fn preview(&mut self, request: Option<ChangeRequest>, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            Some(request) => {
                if self.chain.first().is_some_and(|shown| *shown == request) {
                    return;
                }
                self.chain = vec![request];
                self.show(0, None, window, cx);
            }
            None => self.clear(cx),
        }
    }

    /// Shows the chain's change at `index`, from `start`.
    pub(crate) fn show(&mut self, index: usize, start: Option<Start>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.chain.get(index).cloned() else { return };
        self.index = index;
        self.load += 1;
        let load = self.load;
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            // Outside of this window's update, as it may be the project's, which can't be read or updated in its own.
            let app: gpui::AsyncApp = (**cx).clone();
            let Some((project, editors)) = app.update(|cx| editors(&root, cx)) else { return };
            let asked =
                project.update(cx, |_, window, cx| editors.update(cx, |editors, cx| editors.load_change(request.clone(), window, cx)));
            let Ok(task) = asked else { return };
            let loaded = task.await;
            let has_window = this.read_with(cx, |this, _| this.kind == Kind::Chain && this.load == load).unwrap_or_default();
            if has_window {
                let release = |window: &mut Window, cx: &mut App| {
                    editors.update(cx, |editors, cx| editors.release_compared(Some(&request), window, cx));
                };
                if let Err(error) = project.update(cx, |_, window, cx| release(window, cx)) {
                    log::error!("the project's window is gone: {error}");
                }
            }
            this.update_in(cx, |this, window, cx| match loaded {
                _ if this.load != load => {}
                Ok(contents) => {
                    let (index, count) = (this.index, this.chain.len());
                    // `isNavigationEnabled`: a tree can get other files.
                    let chain = match this.kind {
                        Kind::Single => None,
                        Kind::Chain => Some((index, count)).filter(|_| count > 1),
                        Kind::Tree => Some((index, count)),
                    };
                    let counter = (this.kind != Kind::Single).then(|| crate::change_diff::counter(&this.chain, index));
                    let settings = match this.kind {
                        Kind::Single => DiffPlace::FileHistory,
                        Kind::Chain => DiffPlace::Default,
                        Kind::Tree => DiffPlace::Log,
                    };
                    let place = ChainPlace { settings, ..ChainPlace::of(&request, chain, counter, cx) };
                    let (title, titles) = (request.title(), request.side_titles(this.kind != Kind::Chain));
                    let diff = cx.new(|cx| ClipboardDiff::change(title.clone(), titles, contents, place, window, cx));
                    editors.update(cx, |editors, cx| editors.update_formats(&diff, cx));
                    let changes = editors.read(cx).partial_changes().clone();
                    diff.update(cx, |diff, cx| {
                        diff.track(&request, &changes, cx);
                        if this.kind != Kind::Chain {
                            diff.set_in_tool_window();
                        }
                    });
                    this._subscriptions = vec![
                        cx.subscribe_in(&diff, window, |this, _, event: &GoToChange, window, cx| {
                            this.show(event.0, event.1.clone(), window, cx);
                            if this.kind == Kind::Tree
                                && let Some(request) = this.chain.get(event.0)
                            {
                                cx.emit(ChangePreviewEvent::WentTo(Box::new(request.clone())));
                            }
                        }),
                        cx.subscribe(&diff, |this, _, event: &JumpToSource, cx| {
                            let source = event.clone();
                            this.in_project(cx, |editors, window, cx| editors.open_source(source, window, cx));
                            cx.emit(ChangePreviewEvent::JumpedToSource);
                        }),
                        cx.subscribe(&diff, |this, _, event: &CompareWithClipboard, cx| {
                            let side = event.0.clone();
                            this.in_project(cx, |editors, window, cx| editors.compare_with_clipboard(side, window, cx));
                        }),
                    ];
                    // One that has the focus passes it on to what takes its place.
                    let mut takes_focus = this.kind == Kind::Chain || jolt_ui::popup_window::has_focus(&this.focus, window);
                    if let Some(left) = &this.diff {
                        this.places.leave(left, cx);
                        takes_focus |=
                            left.read(cx).viewer().read(cx).editors().iter().any(|side| side.focus_handle(cx).is_focused(window));
                    }
                    this.places.enter(request, start, &diff, cx);
                    if takes_focus {
                        diff.update(cx, |diff, cx| diff.focus(window, cx));
                    }
                    (this.diff, this.has_failed) = (Some(diff), false);
                    cx.emit(ChangePreviewEvent::Shown(title.into()));
                    cx.notify();
                }
                // `ErrorDiffRequest`.
                Err(error) => {
                    log::error!("Can't load revision content: {error}");
                    this.has_failed = true;
                    if let Some(left) = this.diff.take() {
                        this.places.leave(&left, cx);
                    }
                    cx.emit(ChangePreviewEvent::Shown(request.title().into()));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a file or a comparison in the project's window (`OpenInEditorAction`).
    fn in_project(&self, cx: &mut Context<Self>, open: impl FnOnce(&mut EditorArea, &mut Window, &mut Context<EditorArea>) + 'static) {
        let root = self.root.clone();
        cx.defer(move |cx| {
            let Some((window, editors)) = editors(&root, cx) else { return };
            let opened = window.update(cx, |_, window, cx| editors.update(cx, |editors, cx| open(editors, window, cx)));
            if let Err(error) = opened {
                log::error!("cannot open the file: {error}");
            }
        });
    }
}

impl Focusable for ChangePreview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.diff {
            Some(diff) => {
                let diff = diff.read(cx);
                diff.viewer().read(cx).editors()[diff.current_side(cx)].focus_handle(cx)
            }
            None => self.focus.clone(),
        }
    }
}

impl Render for ChangePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let panel = div()
            .size_full()
            .text_color(jolt_ui::current_theme::editor::foreground(theme))
            .bg(jolt_ui::current_theme::editor::background(theme));
        match &self.diff {
            Some(diff) => panel.child(diff.clone()),
            // `NoDiffRequest`.
            None if self.kind != Kind::Chain || self.has_failed => {
                let text = if self.has_failed { crate::clipboard_diff::CANT_LOAD } else { jolt_ui::status_text::NOTHING_TO_SHOW };
                let message = message_panel(text, cx);
                panel.flex().flex_col().child(empty_header(self.kind == Kind::Tree, window, cx)).child(message)
            }
            None => panel,
        }
    }
}
