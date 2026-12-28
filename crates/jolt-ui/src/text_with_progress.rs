// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/SimpleColoredComponentWithProgress.kt.

//! Colored text with a turning icon at its right end while more of it is on its way (`SimpleColoredComponentWithProgress`), as in the
//! hint for a value that a debugger still computes. The icon takes no room of its own: where the text fills its place, it lies over it.

use gpui::{AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};

use crate::colored_text::ColoredCell;
use crate::spinning_icon::SpinningIcon;

const ICON_SIZE: f32 = 16.;

pub struct TextWithProgress {
    text: ColoredCell,
    /// The place's height, in the middle of which the icon is.
    height: f32,
    icon: Option<Entity<SpinningIcon>>,
}

impl TextWithProgress {
    /// The text as it is for a component `height` high. It is loading at first.
    pub fn new(text: ColoredCell, height: f32, cx: &mut Context<Self>) -> Self {
        Self { text, height, icon: Some(cx.new(|_| SpinningIcon::default())) }
    }

    pub fn set_text(&mut self, text: ColoredCell, cx: &mut Context<Self>) {
        self.text = text;
        cx.notify();
    }

    /// `startLoading` and `stopLoading`.
    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        if self.icon.is_some() != loading {
            self.icon = loading.then(|| cx.new(|_| SpinningIcon::default()));
            cx.notify();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.icon.is_some()
    }
}

impl Render for TextWithProgress {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // `RightCentered.calculateBounds`.
        let top = ((self.height as i32 - ICON_SIZE as i32) / 2) as f32;
        let icon = self.icon.clone().map(|icon| div().absolute().top(px(top)).right_0().size(px(ICON_SIZE)).child(icon));
        div().relative().w_full().h(px(self.height)).child(self.text.clone()).children(icon)
    }
}
