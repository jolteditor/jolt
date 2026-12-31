// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/DiffWindow.java
// - platform/diff-impl/src/com/intellij/diff/impl/DiffWindowBase.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (getWindowMode, closeWindow)
// - platform/diff-impl/src/com/intellij/diff/actions/impl/OpenInEditorAction.kt
// - platform/platform-impl/src/com/intellij/openapi/ui/WindowWrapperBuilder.java

//! A comparison in a window of its own (`DiffWindow`), as Show Diff opens one from a dialog: a modal dialog without buttons over
//! that one, which Escape closes. Jumping to the source closes both.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use jolt_ui::dialog::{DialogOptions, DialogWrapper};
use jolt_util::machine_path::MachinePath;

use crate::change_diff::ChangeRequest;
use crate::change_preview::{ChangePreview, ChangePreviewEvent, editors};

/// `DiffWindowBase.DEFAULT_DIALOG_GROUP_KEY`.
const PLACE_KEY: &str = "DiffContextDialog";
/// `JBUI.DialogSizes.extraLarge`.
const INITIAL_SIZE: gpui::Size<f32> = gpui::Size { width: 1000., height: 700. };

struct DiffWindow {
    comparison: Entity<ChangePreview>,
    /// The change to show once the window is there (`setOnShowCallback`).
    first: Option<usize>,
}

impl DiffWindow {
    fn new(comparison: Entity<ChangePreview>, first: usize, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&comparison, |_, _, event: &ChangePreviewEvent, cx| {
            let own = cx.entity_id();
            match event {
                // `DiffWindowBase.setTitle`.
                ChangePreviewEvent::Shown(title) => {
                    let title = title.clone();
                    cx.with_window(own, |window, cx| DialogWrapper::set_title(title, window, cx));
                }
                // `createAfterNavigateCallback`: the file isn't left behind the dialogs.
                ChangePreviewEvent::WentTo(_) => {}
                ChangePreviewEvent::JumpedToSource => cx.defer(move |cx| {
                    if let Some(window) = DialogWrapper::window_of(own, cx) {
                        DialogWrapper::cancel_with_owners(window, cx);
                    }
                }),
            }
        })
        .detach();
        Self { comparison, first: Some(first) }
    }
}

impl Render for DiffWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(index) = self.first.take() {
            cx.defer_in(window, move |this, window, cx| {
                this.comparison.update(cx, |comparison, cx| comparison.show(index, None, window, cx));
            });
        }
        div()
            .size_full()
            .on_modifiers_changed(crate::diff_viewer::follow_control_key)
            .on_modifiers_changed(|_, _, cx| _ = jolt_ui::menu_bar::alt_alone(cx))
            .child(self.comparison.clone())
    }
}

/// Compares the change at `index` of `chain` over the dialog showing `over`, in the project at `root`
/// (`DiffWindowBase.init`; `DiffUtil.getWindowMode`: modal under a dialog).
pub(crate) fn open(chain: Vec<ChangeRequest>, index: usize, root: &MachinePath, over: gpui::EntityId, cx: &mut App) {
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
            let comparison = cx.new(|cx| ChangePreview::of_chain(root, chain, cx));
            let content = cx.new(|cx| DiffWindow::new(comparison, index, cx));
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
