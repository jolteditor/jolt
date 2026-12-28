// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/CacheDiffRequestProcessor.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/SingleFileDiffPreviewProcessor.kt

//! A comparison of changes inside another view (`CacheDiffRequestProcessor`): a history's preview, or what a comparison's own window
//! shows. The project's window has the documents of the files that it compares.

use std::path::{Path, PathBuf};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div,
};
use jolt_ui::ActiveTheme as _;

use crate::change_diff::ChangeRequest;
use crate::clipboard_diff::{ChainPlace, ClipboardDiff, CompareWithClipboard, GoToChange, JumpToSource};
use crate::diff_places::DiffPlaces;
use crate::diff_viewer::Start;
use crate::editor_area::EditorArea;

/// What it tells its owner.
pub(crate) enum ChangePreviewEvent {
    /// It shows a change with this title.
    Shown(SharedString),
    /// A file is opened from it.
    JumpedToSource,
}

pub(crate) struct ChangePreview {
    /// The project's folder, whose window has the editors.
    root: PathBuf,
    chain: Vec<ChangeRequest>,
    /// Whether it goes through the files of a chain, rather than showing the one its owner has.
    steps: bool,
    /// Counts what was asked for, of which the last is shown.
    load: usize,
    diff: Option<Entity<ClipboardDiff>>,
    places: DiffPlaces,
    /// Its focus while it shows nothing.
    focus: FocusHandle,
    _subscriptions: Vec<gpui::Subscription>,
}

impl gpui::EventEmitter<ChangePreviewEvent> for ChangePreview {}

/// The editors of the project at `root`.
pub(crate) fn editors(root: &Path, cx: &App) -> Option<(AnyWindowHandle, Entity<EditorArea>)> {
    let window = crate::project_window(root, cx)?;
    let workbench = window.downcast::<crate::Workbench>()?.read(cx).ok()?;
    Some((window, workbench.editors.clone()))
}

impl ChangePreview {
    /// One in a tool window that shows single changes (`SingleFileDiffPreviewProcessor`).
    pub(crate) fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            chain: Vec::new(),
            steps: false,
            load: 0,
            diff: None,
            places: DiffPlaces::default(),
            focus: cx.focus_handle(),
            _subscriptions: Vec::new(),
        }
    }

    /// One that goes through the changes of `chain`, and takes the focus.
    pub(crate) fn of_chain(root: PathBuf, chain: Vec<ChangeRequest>, cx: &mut Context<Self>) -> Self {
        Self { chain, steps: true, ..Self::new(root, cx) }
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
            None => {
                self.chain.clear();
                self.load += 1;
                if let Some(diff) = self.diff.take() {
                    self.places.leave(&diff, cx);
                }
                self._subscriptions.clear();
                cx.notify();
            }
        }
    }

    /// Shows the chain's change at `index`, from `start`.
    pub(crate) fn show(&mut self, index: usize, start: Option<Start>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.chain.get(index).cloned() else { return };
        let count = self.chain.len();
        let counter = crate::change_diff::counter(&self.chain, index);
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
            let steps = this.read_with(cx, |this, _| this.steps && this.load == load).unwrap_or_default();
            if steps {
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
                    let place = if this.steps {
                        ChainPlace::of(&request, Some((index, count)).filter(|_| count > 1), Some(counter), cx)
                    } else {
                        ChainPlace::of(&request, None, None, cx)
                    };
                    let (title, titles) = (request.title(), request.side_titles(!this.steps));
                    let diff = cx.new(|cx| ClipboardDiff::change(title.clone(), titles, contents, place, window, cx));
                    editors.update(cx, |editors, cx| editors.update_formats(&diff, cx));
                    let changes = editors.read(cx).partial_changes().clone();
                    diff.update(cx, |diff, cx| {
                        diff.track(&request, &changes, cx);
                        if !this.steps {
                            diff.set_in_tool_window();
                        }
                    });
                    this._subscriptions = vec![
                        cx.subscribe_in(&diff, window, |this, _, event: &GoToChange, window, cx| {
                            this.show(event.0, event.1.clone(), window, cx)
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
                    let mut takes_focus = this.steps || jolt_ui::popup_window::has_focus(&this.focus, window);
                    if let Some(left) = &this.diff {
                        this.places.leave(left, cx);
                        takes_focus |=
                            left.read(cx).viewer().read(cx).editors().iter().any(|side| side.focus_handle(cx).is_focused(window));
                    }
                    this.places.enter(request, start, &diff, cx);
                    if takes_focus {
                        diff.update(cx, |diff, cx| diff.focus(window, cx));
                    }
                    this.diff = Some(diff);
                    cx.emit(ChangePreviewEvent::Shown(title.into()));
                    cx.notify();
                }
                // DiffBundle `error.cant.show.diff.cant.load.revision.content`.
                Err(error) => log::error!("Can't load revision content: {error}"),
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let panel = div()
            .size_full()
            .text_color(jolt_ui::current_theme::editor::foreground(theme))
            .bg(jolt_ui::current_theme::editor::background(theme));
        match &self.diff {
            Some(diff) => panel.child(diff.clone()),
            // `NoDiffRequest`, in the middle (`DiffUtil.createMessagePanel`).
            None if !self.steps => panel
                .flex()
                .items_center()
                .justify_center()
                .text_color(jolt_ui::current_theme::window::info_foreground(theme))
                .child(jolt_ui::status_text::NOTHING_TO_SHOW),
            None => panel,
        }
    }
}
