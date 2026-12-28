// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/browser/LoadingChangesPanel.java.

//! A changes browser whose files are being read: the sign that it loads, and above it why that failed.

use gpui::{
    App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, ScrollHandle, SharedString, Task, Window, div, prelude::*,
    px,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::copyable_label::CopyableLabel;
use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use jolt_ui::scrollbar::{self, Scrollbar};

/// `FixedSizeScrollPanel`.
const ERROR_HEIGHT: f32 = 100.;

pub(crate) struct LoadingChanges {
    loading: Entity<LoadingDecorator>,
    /// Why the changes couldn't be read.
    error: Option<SharedString>,
    error_scroll: (ScrollHandle, Entity<Scrollbar>),
    hiding_error: Option<Task<()>>,
}

impl LoadingChanges {
    pub fn new(cx: &mut App) -> Self {
        let scroll = ScrollHandle::new();
        let bar = scrollbar::for_handle(&scroll, cx);
        Self {
            loading: cx.new(|cx| LoadingDecorator::new(LoadingPlace::Middle, cx).delay(DEFAULT_DELAY)),
            error: None,
            error_scroll: (scroll, bar),
            hiding_error: None,
        }
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// `startLoadingProgress`: the last error stays until it shows that it is loading. `panel` finds this in its owner.
    pub fn start<V: 'static>(&mut self, panel: fn(&mut V) -> &mut Self, cx: &mut Context<V>) {
        self.loading.update(cx, |loading, cx| loading.start(cx));
        self.hiding_error = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEFAULT_DELAY).await;
            this.update(cx, |this, cx| {
                panel(this).error = None;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn stop(&mut self, error: Option<SharedString>, cx: &mut App) {
        self.loading.update(cx, |loading, cx| loading.stop(cx));
        (self.hiding_error, self.error) = (None, error);
    }

    /// `browser` with what this shows over and above it.
    pub fn render<V: 'static>(&self, browser: impl IntoElement, window: &mut Window, cx: &mut Context<V>) -> Div {
        let error = self.error.clone().map(|error| {
            let theme = cx.theme();
            let (handle, bar) = &self.error_scroll;
            let label = CopyableLabel::new("loading-changes-error", error).color(theme.color_or("Label.errorForeground", 0xE55765));
            let content = div().id("loading-changes-error-pane").size_full().overflow_y_scroll().track_scroll(handle).child(label);
            div().flex_none().h(px(ERROR_HEIGHT)).child(scrollbar::pane_border(
                scrollbar::vertical_pane(content, handle, bar, cx),
                window,
                cx,
            ))
        });
        let browser = div().relative().flex_1().min_h_0().child(browser).child(self.loading.clone());
        div().size_full().flex().flex_col().children(error).child(browser)
    }
}
