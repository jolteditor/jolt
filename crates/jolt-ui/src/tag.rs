// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/TagComponent.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/LinkComponent.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/PluginTagBadge.kt

//! A tag, such as those of a plugin: a word on a background of its own, a link to everything else with that tag. Its color gets
//! fainter under the mouse. [`Tag::badge`] has the same as a [`Badge`], as it is in a row.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::badge::{Badge, BadgeColor};
use crate::form::text_at;
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::ActionTexts;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics, Theme};

/// Its border: above and below its text, and at its sides.
const BORDER: (f32, f32) = (1., 8.);
/// How much of its color stays under the mouse.
const HOVERED: f32 = 178. / 255.;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What a tag's word means, which gives it its color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagKind {
    #[default]
    Usual,
    /// Not finished yet ("EAP").
    Early,
    /// Paid for, or free to try ("Trial", "Purchased").
    Trial,
    /// To be paid for ("Paid", "Freemium").
    Paid,
    /// Only for the larger edition of the program ("Pro", "Ultimate").
    LargerEdition,
}

#[derive(IntoElement)]
pub struct Tag {
    id: ElementId,
    text: SharedString,
    kind: TagKind,
    tooltip: Option<SharedString>,
    badge: Option<BadgeColor>,
    tiny: bool,
    on_click: Option<ClickHandler>,
}

impl Tag {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), kind: TagKind::Usual, tooltip: None, badge: None, tiny: false, on_click: None }
    }

    pub fn kind(mut self, kind: TagKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// What IntelliJ says about an early version and about a plugin that has to be paid for.
    pub fn usual_tooltip(kind: TagKind, cx: &App) -> Option<SharedString> {
        let key = match kind {
            TagKind::Early => "tooltip.eap.plugin.version",
            TagKind::Paid => "tooltip.paid.plugin",
            _ => return None,
        };
        ActionTexts::message("messages.IdeBundle", key, &[], cx)
    }

    /// In a pill of this color (`PluginTagBadge`), which the mouse doesn't change.
    pub fn badge(mut self, color: BadgeColor) -> Self {
        self.badge = Some(color);
        self
    }

    /// In smaller letters, on macOS only (`PluginManagerConfigurable.setTinyFont`).
    pub fn tiny(mut self) -> Self {
        self.tiny = cfg!(target_os = "macos");
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

/// The background and the text's color.
fn colors(kind: TagKind, theme: &Theme) -> (gpui::Hsla, gpui::Hsla) {
    let color = |key: &str, light: u32, dark: u32| theme.color_or(key, if theme.is_dark() { dark } else { light });
    let background = match kind {
        TagKind::Usual => color("Plugins.tagBackground", 0xEAEAEC, 0x4D4D4D),
        TagKind::Early => color("Plugins.eapTagBackground", 0xF2D2CF, 0xF2D2CF),
        TagKind::Trial => color("Plugins.trialTagBackground", 0xDBE8DD, 0x45574E),
        TagKind::Paid | TagKind::LargerEdition => color("Plugins.paidTagBackground", 0xD8EDF8, 0x3E505C),
    };
    let foreground = match kind {
        TagKind::LargerEdition => color("Plugins.ultimateTagForeground", 0x222222, 0xFFFFFF),
        _ => color("Plugins.tagForeground", 0x787878, 0x999999),
    };
    (background, foreground)
}

impl RenderOnce for Tag {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tag = div().id(self.id.clone()).relative().flex_none().cursor_pointer();
        let tag = match self.badge {
            Some(color) => tag.child(Badge::new(self.text).color(color)),
            None => {
                let theme = cx.theme();
                // `RelativeFont.TINY`.
                let size = if self.tiny { crate::fonts::relative_size(theme.ui_font_size, -2) } else { theme.ui_font_size };
                let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
                let width = f32::from(java_string_width(&self.text, &crate::fonts::ui_font(&theme.ui_font_family), size, window));
                let (background, foreground) = colors(self.kind, theme);
                let text = text_at(self.text, BORDER.1, metrics.label_baseline(BORDER.0 as i32, metrics.height), size, foreground, cx);
                tag.w(px(width + 2. * BORDER.1))
                    .h(px(metrics.height as f32 + 2. * BORDER.0))
                    .bg(background)
                    .hover(|style| style.bg(background.alpha(HOVERED)))
                    .child(text)
            }
        };
        let tag = tag.on_any_mouse_down(|_, window, _| window.prevent_default());
        let (mut tag, stayed) = crate::press::ends_outside(tag, &self.id, window, cx);
        if let Some(handler) = self.on_click {
            tag = tag.on_click(move |event, window, cx| {
                if stayed.get() {
                    handler(event, window, cx)
                }
            });
        }
        match self.tooltip {
            Some(tooltip) => HelpTooltip::by_place(move |_, _| Some(tooltip.clone()))
                .install_on(tag, (self.id, "tooltip"), window, cx)
                .into_any_element(),
            None => tag.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext, point};

    struct Host(usize);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let this = cx.weak_entity();
            let clicked = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, _| this.0 += 1).ok();
            };
            div().size_full().child(div().flex().child(Tag::new("tag", "Languages").on_click(clicked)))
        }
    }

    #[gpui::test]
    fn all_of_it_is_a_link(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (host, mut cx) = cx.add_window_view(|_, _| Host(0));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        cx.simulate_click(point(px(2.), px(2.)), Modifiers::default());
        assert_eq!(host.read_with(cx, |host, _| host.0), 1);
        // A press that ends somewhere else does nothing.
        cx.simulate_mouse_down(point(px(2.), px(2.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(px(300.), px(300.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(px(300.), px(300.)), MouseButton::Left, Modifiers::default());
        assert_eq!(host.read_with(cx, |host, _| host.0), 1);
    }
}
