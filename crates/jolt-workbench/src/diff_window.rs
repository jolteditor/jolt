// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/DiffWindow.java
// - platform/diff-impl/src/com/intellij/diff/impl/DiffWindowBase.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (getWindowMode, closeWindow)
// - platform/diff-impl/src/com/intellij/diff/actions/impl/OpenInEditorAction.kt
// - platform/platform-impl/src/com/intellij/openapi/ui/WindowWrapperBuilder.java

//! A comparison in a window of its own (`DiffWindow`), as Show Diff opens one from a dialog: a modal dialog without buttons over
//! that one, which Escape closes. Jumping to the source closes both.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::dialog::{DialogOptions, DialogWrapper};

use crate::change_diff::ChangeRequest;
use crate::clipboard_diff::{ChainPlace, ClipboardDiff, CompareWithClipboard, GoToChange, JumpToSource};
use crate::diff_places::DiffPlaces;
use crate::diff_viewer::Start;
use crate::editor_area::EditorArea;

/// `DiffWindowBase.DEFAULT_DIALOG_GROUP_KEY`.
const PLACE_KEY: &str = "DiffContextDialog";
/// `JBUI.DialogSizes.extraLarge`.
const INITIAL_SIZE: gpui::Size<f32> = gpui::Size { width: 1000., height: 700. };

struct DiffWindow {
    chain: Vec<ChangeRequest>,
    /// The project's folder, whose window has the editors.
    root: PathBuf,
    /// The change to show once the window is there (`setOnShowCallback`).
    first: Option<usize>,
    diff: Option<Entity<ClipboardDiff>>,
    places: DiffPlaces,
    _subscriptions: Vec<gpui::Subscription>,
}

/// The editors of the project at `root`.
fn editors(root: &Path, cx: &App) -> Option<(gpui::AnyWindowHandle, Entity<EditorArea>)> {
    let window = crate::project_window(root, cx)?;
    let workbench = window.downcast::<crate::Workbench>()?.read(cx).ok()?;
    Some((window, workbench.editors.clone()))
}

impl DiffWindow {
    /// Shows the chain's change at `index`, from `start`; the window takes its title (`DiffWindowBase.setTitle`).
    fn show(&mut self, index: usize, start: Option<Start>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.chain.get(index).cloned() else { return };
        let count = self.chain.len();
        let counter = crate::change_diff::counter(&self.chain, index);
        // The project's window has the documents.
        let Some((project, editors)) = editors(&self.root, cx) else { return };
        let load = |window: &mut Window, cx: &mut App| editors.update(cx, |editors, cx| editors.load_change(request.clone(), window, cx));
        let Ok(task) = project.update(cx, |_, window, cx| load(window, cx)) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let loaded = task.await;
            this.update_in(cx, |this, window, cx| match loaded {
                Ok(contents) => {
                    let released = project.update(cx, |_, window, cx| {
                        editors.update(cx, |editors, cx| editors.release_compared(Some(&request), window, cx));
                    });
                    if let Err(error) = released {
                        log::error!("the project's window is gone: {error}");
                    }
                    let title = request.title();
                    DialogWrapper::set_title(title.clone(), window, cx);
                    let place = ChainPlace::of(&request, Some((index, count)).filter(|_| count > 1), Some(counter), cx);
                    let titles = request.side_titles(false);
                    let diff = cx.new(|cx| ClipboardDiff::change(title, titles, contents, place, window, cx));
                    editors.update(cx, |editors, cx| editors.update_formats(&diff, cx));
                    let changes = editors.read(cx).partial_changes().clone();
                    diff.update(cx, |diff, cx| diff.track(&request, &changes, cx));
                    this._subscriptions = vec![
                        cx.subscribe_in(&diff, window, |this, _, event: &GoToChange, window, cx| {
                            this.show(event.0, event.1.clone(), window, cx)
                        }),
                        cx.subscribe(&diff, |this, _, event: &JumpToSource, cx| {
                            let source = event.clone();
                            this.in_project(cx, |editors, window, cx| editors.open_source(source, window, cx));
                            // `createAfterNavigateCallback`: the file isn't left behind the dialogs.
                            let own = cx.entity_id();
                            cx.defer(move |cx| {
                                if let Some(window) = DialogWrapper::window_of(own, cx) {
                                    DialogWrapper::cancel_with_owners(window, cx);
                                }
                            });
                        }),
                        cx.subscribe(&diff, |this, _, event: &CompareWithClipboard, cx| {
                            let side = event.0.clone();
                            this.in_project(cx, |editors, window, cx| editors.compare_with_clipboard(side, window, cx));
                        }),
                    ];
                    if let Some(left) = &this.diff {
                        this.places.leave(left, cx);
                    }
                    this.places.enter(request, start, &diff, cx);
                    diff.update(cx, |diff, cx| diff.focus(window, cx));
                    this.diff = Some(diff);
                    cx.notify();
                }
                // DiffBundle `error.cant.show.diff.cant.load.revision.content`.
                Err(error) => log::error!("Can't load revision content: {error}"),
            })
            .ok();
        })
        .detach();
    }

    /// Opens a file or a comparison in the project's window (`OpenInEditorAction`), behind this one.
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

impl Render for DiffWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(index) = self.first.take() {
            cx.defer_in(window, move |this, window, cx| this.show(index, None, window, cx));
        }
        let theme = cx.theme();
        div()
            .size_full()
            .on_modifiers_changed(crate::diff_viewer::follow_control_key)
            .on_modifiers_changed(|_, _, cx| _ = jolt_ui::menu_bar::alt_alone(cx))
            .text_color(jolt_ui::current_theme::editor::foreground(theme))
            .bg(jolt_ui::current_theme::editor::background(theme))
            .children(self.diff.clone())
    }
}

/// Compares the change at `index` of `chain` over the dialog showing `over`, in the project at `root`
/// (`DiffWindowBase.init`; `DiffUtil.getWindowMode`: modal under a dialog).
pub(crate) fn open(chain: Vec<ChangeRequest>, index: usize, root: &Path, over: gpui::EntityId, cx: &mut App) {
    if chain.is_empty() {
        return;
    }
    let root = root.to_owned();
    // The dialog may be handling the click that asks for this.
    cx.defer(move |cx| {
        let Some(parent) = DialogWrapper::window_of(over, cx) else { return };
        let opened = parent.update(cx, |_, parent, cx| {
            let place = jolt_settings::window_state::dialog_place(&root, PLACE_KEY, parent, cx);
            let project = root.clone();
            let content = cx.new(|_| DiffWindow {
                chain,
                root,
                first: Some(index),
                diff: None,
                places: DiffPlaces::default(),
                _subscriptions: Vec::new(),
            });
            let options = DialogOptions {
                content_border: false,
                initial_size: Some(INITIAL_SIZE),
                content_min_size: Some(gpui::Size::default()),
                place: Some(place),
                ..DialogOptions::new("", content, INITIAL_SIZE)
            };
            let closed = move |_, cx: &mut App| {
                // Once the dialog is gone, whose window this may be.
                let project = project.clone();
                cx.defer(move |cx| {
                    if let Some((window, editors)) = editors(&project, cx) {
                        let released =
                            window.update(cx, |_, window, cx| editors.update(cx, |editors, cx| editors.release_compared(None, window, cx)));
                        if let Err(error) = released {
                            log::error!("the project's window is gone: {error}");
                        }
                    }
                });
            };
            DialogWrapper::open(options, parent, closed, cx);
        });
        if let Err(error) = opened {
            log::error!("cannot open the comparison: {error}");
        }
    });
}
