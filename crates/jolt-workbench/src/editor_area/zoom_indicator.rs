// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/zoomIndicator/AttachZoomIndicator.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/zoomIndicator/ZoomIndicatorManager.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/zoomIndicator/ZoomIndicatorView.kt

//! The balloon at the bottom of an editor that tells its font's new size.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use jolt_editor::{Editor, GeneralSettings};
use jolt_ui::advanced_settings::SHOW_ZOOM_INDICATOR;
use jolt_ui::balloon::{self, BalloonStyle};
use jolt_ui::grid_layout_manager::Rectangle;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::{ActionButton, ActiveTheme as _, gui_form};

use super::{EditorArea, TabContent};

const TIMEOUT: Duration = Duration::from_millis(5000);
const BUNDLE: &str = "messages.IdeBundle";

/// `MigLayout("novisualpadding, ins 0")` with its components' constraints: the gap between them, the label's place and least
/// width, the space under the texts, and the settings button's side.
const GAP: i32 = 7;
const LABEL_LEFT: i32 = 3;
const LABEL_WIDTH: i32 = 100;
const BELOW_TEXT: i32 = 1;
const BUTTON: i32 = 22;
/// The room for the focus ring at an `ActionLink`'s sides (`DefaultLinkButtonUI`).
const LINK_INSET: i32 = 1;

#[derive(Default)]
pub(crate) struct ZoomIndicator {
    shown: Option<Shown>,
    /// Closes the balloon. One that is already waiting closes a newer balloon too, as the first to end cancels the others
    /// (`cancelBalloonAlarmRequest`).
    alarm: Option<Task<()>>,
}

struct Shown {
    editor: Entity<Editor>,
    hovered: bool,
    /// A key other than a modifier closes it (`myHideOnKey`).
    _keys: Subscription,
}

impl EditorArea {
    /// `createOrGetBalloon`. A balloon that already shows tells the new size by itself.
    pub(crate) fn show_zoom_indicator(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        cx.notify();
        let shows = self.zoom_indicator.shown.as_ref().is_some_and(|shown| shown.editor == editor);
        if shows || !SHOW_ZOOM_INDICATOR.is_on() {
            return;
        }
        let area = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            // gpui gives a key for a modifier pressed and let go.
            if !matches!(event.keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
                area.update(cx, |area, cx| area.close_zoom_indicator(cx)).ok();
            }
        });
        self.zoom_indicator.shown = Some(Shown { editor, hovered: false, _keys: keys });
        if self.zoom_indicator.alarm.is_none() {
            self.zoom_indicator.alarm = Some(Self::zoom_indicator_alarm(cx));
        }
    }

    fn zoom_indicator_alarm(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |area, cx| {
            loop {
                cx.background_executor().timer(TIMEOUT).await;
                let waits = area.update(cx, |area, cx| {
                    let hovered = area.zoom_indicator.shown.as_ref().is_some_and(|shown| shown.hovered);
                    if !hovered {
                        area.close_zoom_indicator(cx);
                        area.zoom_indicator.alarm = None;
                    }
                    hovered
                });
                if !waits.unwrap_or(false) {
                    return;
                }
            }
        })
    }

    pub(crate) fn close_zoom_indicator(&mut self, cx: &mut Context<Self>) {
        if self.zoom_indicator.shown.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn render_zoom_indicator(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.zoom_indicator.shown.as_ref()?.editor.clone();
        let shows = self.tabs.iter().any(|tab| {
            let is_it = |content: &TabContent| matches!(content, TabContent::Editor(e) if *e == editor);
            is_it(&tab.content) || tab.mirrors.values().any(is_it)
        });
        if !shows {
            self.zoom_indicator.shown = None;
            return None;
        }
        let size = editor.read(cx).font_size(cx);
        let (to_reset, of_all) = Editor::font_size_to_reset(false, cx);
        let message = |key: &str, args: &[&str]| ActionTexts::message(BUNDLE, key, args, cx).unwrap_or_default();
        let label = message("action.reset.font.size.info", &[&((size + 0.5) as i32).to_string()]);
        let key = if of_all { "action.reset.font.size.all.editors" } else { "action.reset.font.size" };
        let link = message(key, &[&to_reset.to_string()]);

        let settings_text = message("action.open.editor.settings.text", &[]);

        let label_size = gui_form::label_size(&label, window, cx);
        let link_width = LinkLabel::size(&link, false, window, cx).0.ceil() as i32;
        let text = |x, width| {
            let y = (BUTTON - label_size.height - BELOW_TEXT) / 2;
            Some(Rectangle { x, y, width, height: label_size.height })
        };
        let link_left = LABEL_LEFT + label_size.width.max(LABEL_WIDTH) + GAP;
        let button_left = link_left + LINK_INSET + link_width + LINK_INSET + GAP;
        let area = cx.weak_entity();
        let reset = LinkLabel::new("reset-font-size", link).font_size(cx.theme().ui_font_size).disabled(size == to_reset).on_click(
            move |_, window, cx| {
                editor.update(cx, |editor, cx| editor.reset_font_size(false, window, cx));
                area.update(cx, |area, cx| area.close_zoom_indicator(cx)).ok();
            },
        );
        let settings = ActionButton::new("zoom-settings", "expui/general/settings.svg")
            .size(px(BUTTON as f32))
            .tooltip(settings_text)
            .on_click(cx.listener(|area, _, _, cx| {
                area.close_zoom_indicator(cx);
                let name = area.root.file_name().unwrap_or_default().to_string_lossy().into_owned();
                // `checkbox.enable.ctrl.mousewheel.changes.font.size.hint`.
                jolt_settings::open_filtered(Some((name.into(), area.root.clone())), "preferences.editor", "Change font size", cx);
            }));
        let content = div()
            .id("zoom-indicator")
            .relative()
            .w(px((button_left + BUTTON) as f32))
            .h(px(BUTTON as f32))
            .on_hover(cx.listener(|area, hovered: &bool, _, _| {
                if let Some(shown) = &mut area.zoom_indicator.shown {
                    shown.hovered = *hovered;
                }
            }))
            .children(gui_form::label(label, text(LABEL_LEFT, LABEL_WIDTH.max(label_size.width)), cx))
            .children(gui_form::place(text(link_left + LINK_INSET, link_width), reset))
            .children(gui_form::place(Some(Rectangle { x: button_left, y: 0, width: BUTTON, height: BUTTON }), settings));

        let theme = cx.theme();
        let style = BalloonStyle {
            fill: theme.color_or("Toolbar.Floating.background", if theme.is_dark() { 0x454A4D } else { 0xEDEDED }),
            border: theme.color_or("Toolbar.Floating.borderColor", if theme.is_dark() { 0x43454A } else { 0xEBECF0 }),
            arc: theme.int("ToolTip.arc", 4) as f32,
            callout_shift: 0.,
            // Within the content, for the pointer to be over the balloon there too.
            insets: (0., 0., 0., 0.),
            ..BalloonStyle::tooltip(theme)
        };
        // `RelativePoint.getSouthOf` the editor, or all of them.
        let shown = self.zoom_indicator.shown.as_ref()?;
        let around = if GeneralSettings::get(cx).wheel_zooms_all { self.groups.area.get() } else { shown.editor.read(cx).painted_bounds() };
        let south = ((f32::from(around.origin.x) + f32::from(around.size.width) / 2.).trunc(), f32::from(around.bottom()));
        let pane = window.viewport_size().map(f32::from);
        let (top, left, bottom, right) = balloon::DEFAULT_INSETS;
        let size = ((button_left + BUTTON) as f32 + left + right, BUTTON as f32 + top + bottom);
        let placement = balloon::place_without_pointer(&style, size, south, (pane.width, pane.height));
        let content = div()
            .occlude()
            .pt(px(top))
            .pb(px(bottom))
            .pl(px(left))
            .pr(px(right))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|area, _, _, cx| area.close_zoom_indicator(cx)))
            .child(content);
        Some(balloon::render(&style, &placement, 1., content.into_any_element(), window, cx))
    }
}
