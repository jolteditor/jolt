// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/InplaceButton.java.

//! An icon that can be pressed (`InplaceButton`), as small as it is and with no background. It doesn't take the focus.

use std::rc::Rc;

use gpui::{
    App, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};

use crate::action_button::ClickHandler;
use crate::help_tooltip::HelpTooltip;

/// How wide and high it is, its icon's size.
pub const SIZE: f32 = 16.;

#[derive(IntoElement)]
pub struct InplaceButton {
    id: ElementId,
    icon: SharedString,
    hovered: Option<SharedString>,
    disabled: bool,
    help: Option<HelpTooltip>,
    on_click: Option<ClickHandler>,
}

impl InplaceButton {
    pub fn new(id: impl Into<ElementId>, icon: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon: icon.into(), hovered: None, disabled: false, help: None, on_click: None }
    }

    /// Another icon while the mouse is over it.
    pub fn hovered(mut self, icon: impl Into<SharedString>) -> Self {
        self.hovered = Some(icon.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn help(mut self, help: HelpTooltip) -> Self {
        self.help = Some(help);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for InplaceButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let group = SharedString::from(format!("inplace-button-{}", self.id));
        let place = || div().absolute().top_0().left_0();
        let mut button = div().id(self.id.clone()).group(group.clone()).relative().flex_none().size(px(SIZE));
        button = match self.hovered.filter(|_| !self.disabled) {
            Some(hovered) => button
                .child(place().group_hover(group.clone(), |style| style.invisible()).child(crate::icon(self.icon)))
                .child(place().invisible().group_hover(group, |style| style.visible()).child(crate::icon(hovered))),
            None => button.child(place().child(crate::icon(self.icon).disabled(self.disabled))),
        };
        if let Some(help) = self.help {
            button = help.install_on(button, self.id.clone(), window, cx);
        }
        // What it is on doesn't get its presses.
        button = button.on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        });
        match self.on_click.filter(|_| !self.disabled) {
            Some(handler) => button.on_click(move |event, window, cx| {
                cx.stop_propagation();
                if !crate::press::is_close_click(event) {
                    handler(event, window, cx);
                }
            }),
            None => button,
        }
    }
}
