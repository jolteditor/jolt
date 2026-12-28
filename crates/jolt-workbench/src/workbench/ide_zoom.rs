// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ZoomIdeAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ui/ideScaleIndicator/IdeScaleIndicator.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ui/ideScaleIndicator/IdeScaleIndicatorManager.kt

//! The actions that zoom the whole UI, and the balloon that tells the new scale.

use std::time::Duration;

use gpui::Size;
use jolt_ui::balloon::{self, BalloonStyle};
use jolt_ui::grid_layout_manager::Rectangle;
use jolt_ui::gui_form;
use jolt_ui::ide_scale::{self, IdeScale};
use jolt_ui::link_label::LinkLabel;

use super::*;
use crate::main_menu::message;

const BUNDLE: &str = "messages.UIBundle";

/// `POPUP_TIMEOUT`, and `POPUP_SHORT_TIMEOUT` while the mouse is over the balloon.
const TIMEOUT: Duration = Duration::from_secs(4);
const SHORT_TIMEOUT: Duration = Duration::from_secs(1);
/// `showIndicator`: how far above the frame's bottom the balloon is.
const ABOVE_BOTTOM: f32 = 70.;
/// `IdeScaleIndicator`: its border, and the gap before the link.
const BORDER: i32 = 6;
const GAP: i32 = 18;
/// The room for the focus ring at the sides of an `ActionLink`'s text (`DefaultLinkButtonUI`).
const LINK_INSET: i32 = 1;

/// The scale that an action changes to; none for another action, or where there is no such scale (`update`).
fn target(id: &str, cx: &App) -> Option<i32> {
    let scale = IdeScale::get(cx);
    match id {
        "ZoomInIdeAction" => scale.increased(),
        "ZoomOutIdeAction" => scale.decreased(),
        "ResetIdeScaleAction" => Some(scale.current_default()).filter(|default| *default != scale.current()),
        _ => None,
    }
}

/// Whether one of the actions that zoom applies: none for another action.
pub(crate) fn is_enabled(id: &str, cx: &App) -> Option<bool> {
    matches!(id, "ZoomInIdeAction" | "ZoomOutIdeAction" | "ResetIdeScaleAction").then(|| target(id, cx).is_some())
}

/// `setCurrentIdeScale`.
pub(super) fn set_scale(percent: i32, cx: &mut App) {
    let scale = IdeScale::get(cx);
    if scale.current() == percent {
        return;
    }
    scale.with_current(percent).set(cx);
    jolt_settings::save(cx);
    // `SwitchIdeScaleAction` has the scale in its text.
    cx.defer(crate::main_menu::rebuild);
}

/// `ZoomIdeAction.zoomTo`: every project's window tells the new scale.
pub(super) fn perform(id: &str, cx: &mut App) -> bool {
    let Some(percent) = target(id, cx) else { return false };
    set_scale(percent, cx);
    // After the windows have taken the scale.
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            for window in crate::project_windows(cx) {
                let shown = window.update(cx, |_, window, cx| {
                    let Some(workbench) = crate::front_workbench(window, cx) else { return };
                    let indicator = workbench.read(cx).scale_indicator.clone();
                    indicator.update(cx, |indicator, cx| indicator.show(percent, window, cx));
                });
                if let Err(error) = shown {
                    log::error!("cannot tell the new scale: {error}");
                }
            }
        })
    })
    .detach();
    true
}

/// `IdeScaleIndicatorManager`: a project window's balloon.
#[derive(Default)]
pub(super) struct ScaleIndicator {
    shown: Option<Shown>,
}

struct Shown {
    percent: i32,
    hovered: bool,
    /// The window's size on the screen: the balloon closes with another one (`myHideOnFrameResize`).
    frame: Size<Pixels>,
    _alarm: gpui::Task<()>,
    /// A key other than a modifier closes it (`myHideOnKey`).
    _keys: gpui::Subscription,
}

fn size_on_screen(window: &Window) -> Size<Pixels> {
    window.viewport_size().map(|side| (side * ide_scale::factor()).round())
}

impl ScaleIndicator {
    /// `showIndicator`.
    fn show(&mut self, percent: i32, window: &Window, cx: &mut Context<Self>) {
        let alarm = cx.spawn(async move |this, cx| {
            let mut timeout = TIMEOUT;
            loop {
                cx.background_executor().timer(timeout).await;
                // `cancelPopupIfNotHovered`.
                let hovered = this.update(cx, |this, cx| {
                    let hovered = this.shown.as_ref().is_some_and(|shown| shown.hovered);
                    if !hovered {
                        this.hide(cx);
                    }
                    hovered
                });
                if !hovered.unwrap_or(false) {
                    return;
                }
                timeout = SHORT_TIMEOUT;
            }
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            // gpui gives a key for a modifier pressed and let go.
            if !matches!(event.keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
                this.update(cx, |this, cx| this.hide(cx)).ok();
            }
        });
        self.shown = Some(Shown { percent, hovered: false, frame: size_on_screen(window), _alarm: alarm, _keys: keys });
        cx.notify();
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            cx.notify();
        }
    }
}

impl Render for ScaleIndicator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown.as_ref().is_some_and(|shown| shown.frame != size_on_screen(window)) {
            self.shown = None;
        }
        let Some(percent) = self.shown.as_ref().map(|shown| shown.percent) else { return div().into_any_element() };
        let default = IdeScale::get(cx).current_default();
        let label = message(BUNDLE, "ide.scale.indicator.current.scale.format", &[&percent.to_string()], cx);
        let label_size = gui_form::label_size(&label, window, cx);
        let link = (percent != default).then(|| {
            let text = message(BUNDLE, "ide.scale.indicator.reset.scale.format", &[&default.to_string()], cx);
            (LinkLabel::size(&text, false, window, cx).0.ceil() as i32, text)
        });
        let at = |x, width| Some(Rectangle { x, y: BORDER, width, height: label_size.height });
        let link_left = BORDER + label_size.width + GAP + LINK_INSET;
        let right = link.as_ref().map_or(BORDER + label_size.width, |(width, _)| link_left + width + LINK_INSET);
        let size = gpui::size((right + BORDER) as f32, (2 * BORDER + label_size.height) as f32);
        let link = link.and_then(|(width, text)| {
            let reset = LinkLabel::new("reset-ide-scale", text).action().on_click(|_, _, cx| {
                perform("ResetIdeScaleAction", cx);
            });
            gui_form::place(at(link_left, width), reset)
        });
        let content = div()
            .id("ide-scale-indicator")
            .relative()
            .w(px(size.width))
            .h(px(size.height))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                if let Some(shown) = &mut this.shown {
                    shown.hovered = *hovered;
                }
            }))
            .children(gui_form::label(label, at(BORDER, label_size.width), cx))
            .children(link);

        let theme = cx.theme();
        let style = BalloonStyle {
            fill: theme.color_or("Panel.background", if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 }),
            border: theme.color_or("Editor.Toolbar.borderColor", if theme.is_dark() { 0x43454A } else { 0xEBECF0 }),
            arc: theme.int("ToolTip.arc", 4) as f32,
            callout_shift: 0.,
            // Within the content, which takes the clicks.
            insets: (0., 0., 0., 0.),
            ..BalloonStyle::tooltip(theme)
        };
        let frame = window.viewport_size().map(f32::from);
        let point = ((frame.width / 2.).trunc(), frame.height.trunc() - ABOVE_BOTTOM);
        let (top, left, bottom, right) = balloon::DEFAULT_INSETS;
        let size = (size.width + left + right, size.height + top + bottom);
        let placement = balloon::place_without_pointer(&style, size, point, (frame.width, frame.height));
        let content = div()
            .occlude()
            .pt(px(top))
            .pb(px(bottom))
            .pl(px(left))
            .pr(px(right))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.hide(cx)))
            .child(content);
        balloon::render(&style, &placement, 1., content.into_any_element(), window, cx)
    }
}
