// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/platform-impl/src/com/intellij/ui/popup/BalloonPopupBuilderImpl.java

//! A balloon with a label that shows at a point of its owner and goes by itself
//! (`JBPopupFactory.createBalloonBuilder(new JLabel(text))` with a fadeout time), such as an error
//! under a field: it fades in, and fades out after its time, at a key or at a press outside it.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement as _, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString, Styled as _,
    Subscription, Window, canvas, div, px,
};

use crate::balloon::{self, BalloonStyle, Placement, Position};
use crate::tool_window_balloon::MessageType;
use crate::wrapped_text::{Run, WrappedText, natural_width, soft_breaks};
use crate::{ActiveTheme as _, FontMetrics, Theme};

/// `BalloonPopupBuilderImpl.myAnimationCycle`.
const ANIMATION_CYCLE: Duration = Duration::from_millis(500);
/// `BalloonImpl.ARC`'s default (`ToolTip.arc`).
const ARC: i32 = 4;
/// A message's border (`JBUI.Borders.empty(2, 4)`), and its icon with the gap after it (`JLabel.getIconTextGap` by 1.5).
const MESSAGE_BORDER: (f32, f32) = (4., 2.);
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 6.;

struct Shown {
    id: usize,
    text: SharedString,
    /// How much of its content's width a window too narrow for it takes away.
    cut: f32,
    /// What kind of message it is, or none for a label alone.
    message: Option<MessageType>,
    has_icon: bool,
    style: BalloonStyle,
    placement: Placement,
    /// The window's size when it was placed.
    pane: gpui::Size<Pixels>,
    opacity: f32,
    hiding: bool,
}

/// The balloons an owner shows: one hiding fades out while the next fades in.
pub struct LabelBalloons<V: 'static> {
    shown: Vec<Shown>,
    next: usize,
    this: fn(&mut V) -> &mut Self,
    /// Hides them at a key (`setHideOnKeyOutside`).
    keys: Option<Subscription>,
}

impl<V: 'static> LabelBalloons<V> {
    /// `this` finds the balloons in their owner.
    pub fn new(this: fn(&mut V) -> &mut Self) -> Self {
        Self { shown: Vec::new(), next: 0, this, keys: None }
    }

    /// An error's balloon (`HintUtil.getErrorColor`), with the builder's own border
    /// (`MessageType.INFO`).
    pub fn error_style(theme: &Theme) -> BalloonStyle {
        let dark = theme.is_dark();
        BalloonStyle {
            fill: theme.color_or("Editor.ToolTip.errorBackground", 0x000000),
            border: theme.color_or("Notification.ToolWindow.informativeBorderColor", if dark { 0x85997A } else { 0xA0BF9D }),
            arc: theme.int("ToolTip.arc", ARC) as f32,
            callout_shift: 0.,
            ..BalloonStyle::tooltip(theme)
        }
    }

    /// A message for `fadeout` (`createHtmlTextBalloonBuilder` with a `MessageType`), at that side of `point`. With
    /// `Duration::MAX` it stays until a key or a press.
    #[expect(clippy::too_many_arguments, reason = "what the builder is told")]
    pub fn show_message(
        &mut self,
        kind: MessageType,
        text: impl Into<SharedString>,
        point: Point<Pixels>,
        position: Position,
        fadeout: Duration,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let style = Self::message_style(kind, cx.theme());
        self.show_as(Some(kind), true, text.into(), point, position, style, fadeout, window, cx);
    }

    /// The same without its icon, below `point`.
    pub fn show_plain_message(
        &mut self,
        kind: MessageType,
        text: impl Into<SharedString>,
        point: Point<Pixels>,
        fadeout: Duration,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let style = Self::message_style(kind, cx.theme());
        self.show_as(Some(kind), false, text.into(), point, Position::Below, style, fadeout, window, cx);
    }

    fn message_style(kind: MessageType, theme: &Theme) -> BalloonStyle {
        let (fill, border, _) = message_colors(kind, theme);
        BalloonStyle { fill, border, ..Self::error_style(theme) }
    }

    /// `Balloon.show(point, Position.below)`: `text` below `point` (in the window), for `fadeout`
    /// once it has faded in.
    pub fn show(
        &mut self,
        text: impl Into<SharedString>,
        point: Point<Pixels>,
        style: BalloonStyle,
        fadeout: Duration,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.show_as(None, false, text.into(), point, Position::Below, style, fadeout, window, cx);
    }

    #[expect(clippy::too_many_arguments, reason = "what the two kinds of balloon differ in")]
    fn show_as(
        &mut self,
        message: Option<MessageType>,
        has_icon: bool,
        text: SharedString,
        point: Point<Pixels>,
        position: Position,
        style: BalloonStyle,
        fadeout: Duration,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let runs = [Run::new(soft_breaks(&text), font, gpui::Hsla::default())];
        let content = (natural_width(&runs, theme.ui_font_size, window, cx), metrics.height as f32);
        let content = if message.is_some() {
            let (left, top) = MESSAGE_BORDER;
            let icon = if has_icon { (ICON_SIZE + ICON_GAP, ICON_SIZE) } else { (0., 0.) };
            (left + icon.0 + content.0 + left, top + content.1.max(icon.1) + top)
        } else {
            content
        };
        let pane = balloon::Pane::of(window, cx);
        let placement = balloon::place(&style, content, (f32::from(point.x), f32::from(point.y)), position, pane);
        // A balloon wider than the window is cropped to it (`ScreenUtil.moveToFit`). IntelliJ's text would wrap and show its first
        // line only.
        let cut = content.0 - (placement.width - style.insets.1 - style.insets.3);
        let id = self.next;
        self.next += 1;
        self.shown.push(Shown {
            id,
            text,
            cut: cut.max(0.),
            message,
            has_icon,
            style,
            placement,
            pane: window.viewport_size(),
            opacity: 0.,
            hiding: false,
        });
        let (this, owner, handle) = (self.this, cx.weak_entity(), window.window_handle());
        self.keys = Some(cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle() == handle {
                owner.update(cx, |view, cx| this(view).hide(cx)).ok();
            }
        }));
        let fade = balloon::fade(ANIMATION_CYCLE, cx, move |view, progress, cx| {
            let shown = this(view).shown.iter_mut().find(|shown| shown.id == id && !shown.hiding);
            let going = shown.map(|shown| shown.opacity = progress).is_some();
            cx.notify();
            going
        });
        cx.spawn(async move |view, cx| {
            if fade.await && fadeout != Duration::MAX {
                cx.background_executor().timer(fadeout).await;
                view.update(cx, |view, cx| this(view).hide_one(id, cx)).ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Fades out the balloons showing.
    pub fn hide(&mut self, cx: &mut Context<V>) {
        let ids: Vec<usize> = self.shown.iter().filter(|shown| !shown.hiding).map(|shown| shown.id).collect();
        for id in ids {
            self.hide_one(id, cx);
        }
    }

    fn hide_one(&mut self, id: usize, cx: &mut Context<V>) {
        let Some(shown) = self.shown.iter_mut().find(|shown| shown.id == id && !shown.hiding) else { return };
        shown.hiding = true;
        let this = self.this;
        // Backwards from the last frame, wherever the fade in had got to.
        balloon::fade(ANIMATION_CYCLE, cx, move |view, progress, cx| {
            let shown = &mut this(view).shown;
            if let Some(shown) = shown.iter_mut().find(|shown| shown.id == id) {
                shown.opacity = 1. - progress;
            }
            if progress >= 1. {
                shown.retain(|shown| shown.id != id);
            }
            cx.notify();
            true
        })
        .detach();
    }

    /// The balloons, over the window's content, for the owner to add to its element.
    pub fn render(&self, owner: &Entity<V>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let colors: Vec<_> = self
            .shown
            .iter()
            .map(|shown| match shown.message {
                Some(kind) => message_colors(kind, theme).2,
                None => theme.color_or("Label.foreground", 0xDFE1E5),
            })
            .collect();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let this = self.this;
        self.shown
            .iter()
            .zip(colors)
            .map(|(shown, color)| {
                let (id, bounds) = (shown.id, shown.placement.component_bounds(&shown.style));
                let owner = owner.clone();
                let hide = {
                    let owner = owner.clone();
                    move |_: &mut Window, cx: &mut App| owner.update(cx, |view, cx| this(view).hide_one(id, cx))
                };
                // `setHideOnFrameResize`.
                if shown.pane != window.viewport_size() && !shown.hiding {
                    window.defer(cx, hide.clone());
                }
                // `setHideOnClickOutside`.
                let watch = canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                            let at = (f32::from(event.position.x), f32::from(event.position.y));
                            if phase.capture() && !crate::ide_tooltip::contains(bounds, at) {
                                owner.update(cx, |view, cx| this(view).hide_one(id, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size(px(0.));
                let line = if shown.cut == 0. {
                    let runs = vec![Run::new(soft_breaks(&shown.text), font.clone(), color)];
                    WrappedText::new(runs, shown.placement.width, size).into_any_element()
                } else {
                    div()
                        .mt(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(color)
                        .map(|text| {
                            let borders = if shown.message.is_some() { MESSAGE_BORDER.0 * 2. } else { 0. };
                            let borders = borders + if shown.has_icon { ICON_SIZE + ICON_GAP } else { 0. };
                            let insets = shown.style.insets.1 + shown.style.insets.3;
                            text.w(px(shown.placement.width - insets - borders)).overflow_hidden().text_ellipsis()
                        })
                        .child(shown.text.clone())
                        .into_any_element()
                };
                let text = div().relative().h(px(metrics.height as f32)).child(line).child(watch);
                let text = if let Some(kind) = shown.message {
                    // `MessageType.getDefaultIcon`.
                    let icon = match kind {
                        MessageType::Info => "expui/status/info.svg",
                        MessageType::Warning => "expui/status/warning.svg",
                        MessageType::Error => "expui/status/error.svg",
                    };
                    let icon = div().absolute().left(px(MESSAGE_BORDER.0)).top(px(MESSAGE_BORDER.1)).child(crate::icon(icon));
                    let before = MESSAGE_BORDER.0 + if shown.has_icon { ICON_SIZE + ICON_GAP } else { 0. };
                    let text = text.pl(px(before)).pt(px(MESSAGE_BORDER.1));
                    div().relative().children(shown.has_icon.then_some(icon)).child(text).into_any_element()
                } else {
                    text.into_any_element()
                };
                let closes = (!shown.hiding).then(|| balloon::close_click(bounds, hide));
                let text = div().child(text).children(closes).into_any_element();
                balloon::render(&shown.style, &shown.placement, shown.opacity, text, window, cx)
            })
            .collect()
    }
}

/// The fill, the border and the text of a message (`NotificationInfo`).
fn message_colors(kind: MessageType, theme: &Theme) -> (Hsla, Hsla, Hsla) {
    if kind != MessageType::Info {
        return crate::tool_window_balloon::colors(kind, theme);
    }
    let dark = theme.is_dark();
    (
        theme.color_or("Notification.ToolWindow.informativeBackground", if dark { 0x33412E } else { 0xBAEEBA }),
        theme.color_or("Notification.ToolWindow.informativeBorderColor", if dark { 0x85997A } else { 0xA0BF9D }),
        theme.color_chain(&["Notification.ToolWindow.informativeForeground", "ToolTip.foreground"], 0xDFE1E5),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, point, size};

    use super::*;

    struct Host(LabelBalloons<Self>);

    impl gpui::Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            let owner = cx.entity();
            div().size_full().children(self.0.render(&owner, window, cx))
        }
    }

    /// `BalloonImpl`'s listeners: a middle or Shift-click in it, any press beside it, and another size of the window.
    #[gpui::test]
    fn what_hides_it(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (host, mut cx) = cx.add_window_view(|_, _| Host(LabelBalloons::new(|host: &mut Host| &mut host.0)));
        let cx = &mut cx;
        cx.simulate_resize(size(px(600.), px(400.)));
        let at = point(px(300.), px(100.));
        for hides in 0..5 {
            host.update_in(cx, |host, window, cx| {
                let style = LabelBalloons::<Host>::error_style(cx.theme());
                host.0.show("Some message", at, style, Duration::from_secs(60), window, cx);
            });
            cx.run_until_parked_with_frame();
            let bounds = host.read_with(cx, |host, _| {
                let shown = host.0.shown.last().expect("it shows");
                shown.placement.component_bounds(&shown.style)
            });
            let inside = point(px(bounds.0 + bounds.2 / 2.), px(bounds.1 + bounds.3 / 2.));
            match hides {
                0 => cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none()),
                1 => cx.simulate_mouse_down(inside, MouseButton::Middle, Modifiers::none()),
                2 => cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::shift()),
                3 => cx.simulate_mouse_down(point(px(5.), px(5.)), MouseButton::Left, Modifiers::none()),
                _ => cx.simulate_resize(size(px(600.), px(420.))),
            }
            cx.run_until_parked_with_frame();
            let is_hiding = host.read_with(cx, |host, _| host.0.shown.iter().all(|shown| shown.hiding));
            assert_eq!(is_hiding, hides != 0, "{hides}");
            host.update(cx, |host, cx| host.0.hide(cx));
        }
    }
}
