// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/DiffWindowBase.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (getDefaultDiffWindowSize)

//! A comparison in a window of its own (`DiffWindow`), as Show Diff opens one from a dialog: the
//! editor's comparison tab is behind it.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};
use jolt_ui::ActiveTheme as _;

use crate::change_diff::ChangeRequest;
use crate::clipboard_diff::{ClipboardDiff, GoToChange};

pub(crate) struct DiffWindow {
    chain: Vec<ChangeRequest>,
    diff: Option<Entity<ClipboardDiff>>,
    _subscription: Option<gpui::Subscription>,
}

impl DiffWindow {
    /// Shows the chain's change at `index`; the window takes its title (`DiffWindowBase.setTitle`).
    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.chain.get(index).cloned() else { return };
        let count = self.chain.len();
        let counter = crate::change_diff::counter(&self.chain, index);
        let task = {
            let request = request.clone();
            cx.background_spawn(async move { request.load(None) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let loaded = task.await;
            this.update_in(cx, |this, window, cx| match loaded {
                Ok(texts) => {
                    let title = request.title();
                    window.set_window_title(&title);
                    // A diff window has no editors for Jump to Source to open the file in.
                    let place = crate::clipboard_diff::ChainPlace {
                        chain: Some((index, count)),
                        counter,
                        source_path: None,
                        included: request.included,
                        paths: request.title_paths(),
                    };
                    let diff = cx.new(|cx| ClipboardDiff::change(title, request.side_titles(), texts, None, place, window, cx));
                    this._subscription =
                        Some(cx.subscribe_in(&diff, window, |this, _, event: &GoToChange, window, cx| this.show(event.0, window, cx)));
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
}

impl Render for DiffWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .size_full()
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(jolt_ui::current_theme::editor::foreground(theme))
            .bg(jolt_ui::current_theme::editor::background(theme))
            .children(self.diff.clone())
    }
}

/// Opens a window comparing the change at `index` of `chain`, sized as `DiffWindowBase` sizes it:
/// `DiffUtil.getDefaultDiffWindowSize`, 80% of the main screen, centered.
pub(crate) fn open(chain: Vec<ChangeRequest>, index: usize, cx: &mut App) {
    if chain.is_empty() {
        return;
    }
    let screen = cx.primary_display().map(|display| display.bounds().size);
    let size = screen.map_or(gpui::size(px(1000.), px(700.)), |s| gpui::size((s.width * 0.8).floor(), (s.height * 0.8).floor()));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(None, size, cx))),
        titlebar: Some(gpui::TitlebarOptions { title: Some("Diff".into()), ..Default::default() }),
        focus: true,
        show: true,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        jolt_ui::owned_window::decorate_window_header(window, cx);
        cx.new(|cx| {
            let mut diff_window = DiffWindow { chain, diff: None, _subscription: None };
            diff_window.show(index, window, cx);
            diff_window
        })
    })
    .detach();
}
