// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutFilteringPanel.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeyboardShortcutPanel.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/MouseShortcutPanel.java

//! The Find Shortcut popup of the keymap settings: the shortcut whose actions they list.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, Subscription, Window, WindowId, div, point, px, size,
};
use jolt_actions::Shortcut;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::form::field_height;
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::unported::Unported as _;
use jolt_ui::{ActiveTheme as _, FontMetrics, icon};

use crate::keyboard_shortcut_dialog::message;
use crate::shortcut_text_field::{ShortcutTextField, StrokeChanged};

/// `VerticalLayout(2)`, the keyboard panel's border and the fields' columns.
const GAP: f32 = 2.;
const KEYBOARD_BORDER: f32 = 4.;
const COLUMNS: usize = 20;
/// The mouse pad's border at the top (`customLine`) and its label's (`empty(14, 4)`).
const MOUSE_LINE: f32 = 1.;
const MOUSE_LABEL_BORDER: (f32, f32) = (14., 4.);
const ICON_SIZE: f32 = 16.;
/// `JLabel`'s icon gap.
const ICON_TEXT_GAP: f32 = 4.;

pub(crate) enum FilteringEvent {
    /// The `shortcut` property changed.
    Changed,
    Closed,
}

pub(crate) struct ShortcutFilteringPanel {
    first: Entity<ShortcutTextField>,
    second: Entity<ShortcutTextField>,
    second_enabled: bool,
    shortcut: Option<Shortcut>,
    /// The popup's window, and whether the last key pressed there was Escape.
    window: Option<WindowId>,
    escaped: bool,
    focus_second: Option<bool>,
    _keys: Subscription,
}

impl EventEmitter<FilteringEvent> for ShortcutFilteringPanel {}

impl Focusable for ShortcutFilteringPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.first.focus_handle(cx)
    }
}

impl ShortcutFilteringPanel {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        // `showPopup`'s event postprocessor: Escape twice closes the popup. Before the fields'
        // own, which take every key.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let id = window.window_handle().window_id();
            this.update(cx, |this, cx| {
                if this.window != Some(id) {
                    return;
                }
                let escape = event.keystroke.key == "escape";
                if std::mem::replace(&mut this.escaped, escape) && escape {
                    cx.emit(FilteringEvent::Closed);
                }
            })
            .ok();
        });
        let (first, second) = (cx.new(ShortcutTextField::search), cx.new(ShortcutTextField::search));
        for field in [&first, &second] {
            cx.subscribe(field, |this, _, _: &StrokeChanged, cx| this.stroke_changed(cx)).detach();
        }
        Self { first, second, second_enabled: false, shortcut: None, window: None, escaped: false, focus_second: None, _keys: keys }
    }

    pub(crate) fn shortcut(&self) -> Option<&Shortcut> {
        self.shortcut.as_ref()
    }

    /// `setShortcut(null)`: whether there was one.
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) -> bool {
        for field in [&self.first, &self.second] {
            field.update(cx, |field, cx| field.show_stroke(None, cx));
        }
        cx.notify();
        self.shortcut.take().is_some()
    }

    /// `newShortcut`, then `setShortcut`.
    fn update_shortcut(&mut self, cx: &mut Context<Self>) {
        let second = self.second.read(cx).stroke().filter(|_| self.second_enabled).cloned();
        let shortcut = self.first.read(cx).stroke().cloned().map(|first| Shortcut { first, second });
        if self.shortcut != shortcut {
            self.shortcut = shortcut;
            cx.emit(FilteringEvent::Changed);
        }
        cx.notify();
    }

    fn stroke_changed(&mut self, cx: &mut Context<Self>) {
        self.update_shortcut(cx);
        if self.first.read(cx).stroke().is_none() {
            self.focus_second = Some(false);
        } else if self.second_enabled && self.second.read(cx).stroke().is_none() {
            self.focus_second = Some(true);
        }
    }

    fn toggle_second(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.second_enabled = enabled;
        self.update_shortcut(cx);
        self.focus_second = Some(enabled && self.first.read(cx).stroke().is_some());
    }

    fn mouse_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        MOUSE_LINE + 2. * MOUSE_LABEL_BORDER.0 + (metrics.height as f32).max(ICON_SIZE)
    }

    fn field_width(window: &Window, cx: &App) -> f32 {
        jolt_ui::form::field_width(COLUMNS, window, cx)
    }

    /// `showPopup`: under `toolbar` (in the parent's window), the popup's rows starting where its
    /// buttons do (`calcHorizontalAlignment`: its left inset less the popup's own insets).
    pub(crate) fn show(this: &Entity<Self>, toolbar: Bounds<Pixels>, parent: &mut Window, cx: &mut App) {
        const POPUP_INSETS: f32 = 8. + 8.;
        let keyboard = 2. * KEYBOARD_BORDER + field_height(cx) + GAP + checkbox::HEIGHT;
        let title = TitlePanel::new(message("filter.settings.popup.title", cx), true).preferred_width(parent, cx);
        let content = size(
            (Self::field_width(parent, cx) + 2. * KEYBOARD_BORDER).max(title),
            TitlePanel::height(cx) + keyboard + GAP + Self::mouse_height(cx),
        );
        let border = jolt_ui::popup_window::default_content_border(cx);
        let inset = 2. * jolt_ui::popup_window::border_inset(border);
        let content = size(content.width + inset, content.height + inset);
        let left = toolbar.left() + px(jolt_ui::action_toolbar::insets(cx.theme()).left - POPUP_INSETS);
        let origin = parent.bounds().origin + point(left, toolbar.bottom());
        let origin = jolt_ui::popup_window::fitted(jolt_ui::popup_window::shown_at(origin, border), content, parent, cx);
        let popup = jolt_ui::component_popup::ComponentPopup {
            bounds: Bounds::new(origin, content.map(px)),
            stays_when_inactive: false,
            dismissed: || FilteringEvent::Closed,
            closes: |event| matches!(event, FilteringEvent::Closed),
        };
        this.update(cx, |this, _| this.escaped = false);
        jolt_ui::component_popup::show(this.clone(), popup, parent, cx);
    }

    fn render_mouse_pad(cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let content = (metrics.height as f32).max(ICON_SIZE);
        let top = MOUSE_LABEL_BORDER.0;
        let text_top = top as i32 + (content as i32 - metrics.height) / 2;
        let fallback = if theme.is_dark() { 0x4B4F52 } else { 0xF5F5F5 };
        div()
            .relative()
            .h(px(Self::mouse_height(cx)))
            .bg(theme.color_or("Panel.mouseShortcutBackground", fallback))
            .border_t(px(MOUSE_LINE))
            .border_color(theme.color_or("Borders.color", 0x26282C))
            .child(
                div()
                    .absolute()
                    .left(px(MOUSE_LABEL_BORDER.1))
                    .top(px(top + ((content - ICON_SIZE) / 2.).floor()))
                    .child(icon("general/mouse.svg")),
            )
            .child(
                div()
                    .absolute()
                    .left(px(MOUSE_LABEL_BORDER.1 + ICON_SIZE + ICON_TEXT_GAP))
                    .top(metrics.top_for_baseline(metrics.label_baseline(text_top, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    // `UIUtil.getContextHelpForeground`.
                    .text_color(theme.color_or("Label.infoForeground", 0x73767C))
                    .child(message("filter.mouse.pad.label", cx)),
            )
            .unported()
    }
}

impl Render for ShortcutFilteringPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle().window_id());
        if let Some(second) = self.focus_second.take() {
            let focus = if second { &self.second } else { &self.first }.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        let border = jolt_ui::popup_window::default_content_border(cx);
        let width = f32::from(window.viewport_size().width) - 2. * jolt_ui::popup_window::border_inset(border);
        for field in [&self.first, &self.second] {
            field.update(cx, |field, cx| field.set_width(width - 2. * KEYBOARD_BORDER, cx));
        }
        let this = cx.weak_entity();
        let check = CheckBox::new("filter-second-stroke", message("filter.enable.second.stroke.checkbox", cx), self.second_enabled)
            .on_toggle(move |enabled, _, cx| {
                this.update(cx, |this, cx| this.toggle_second(enabled, cx)).ok();
            });
        let keyboard = div()
            .p(px(KEYBOARD_BORDER))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(self.first.clone())
            .child(div().flex().child(check))
            .children(self.second_enabled.then(|| self.second.clone()));
        let theme = cx.theme();
        let title = TitlePanel::new(message("filter.settings.popup.title", cx), true)
            .render(width, window, cx)
            .bg(theme.color_chain(&["Popup.Header.activeBackground", "Popup.background"], 0x26282C))
            .id("title")
            // `setMovable(true)`.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.start_window_move());
        let content = div().size_full().flex().flex_col().child(title).child(
            div().flex().flex_col().gap(px(GAP)).child(keyboard).children((!self.second_enabled).then(|| Self::render_mouse_pad(cx))),
        );
        div()
            .size_full()
            .bg(theme.color_or("Panel.background", 0x191A1C))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(jolt_ui::popup_window::bordered(border, content))
    }
}
