// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/shared/src/com/intellij/util/ui/FilterComponent.java
// - platform/vcs-impl/shared/src/com/intellij/util/ui/InlineIconButton.kt

//! A filter of a list, such as the log's Branch or User filter (`FilterComponent`): its name, the
//! value it is set to, and an icon at its end, the arrow that shows its popup or, once set, the
//! cross that clears it (`InlineIconButton`). A click shows the popup; a middle click clears it.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, icon};

/// `GAP_BEFORE_ARROW`: the room between the value and the icon.
pub const GAP_BEFORE_ARROW: f32 = 3.;
/// `BORDER_SIZE`, the focus ring's thickness and the empty border's width when unfocused, and
/// `wrapBorder`'s empty 2 inside it.
pub const BORDER_SIZE: f32 = 2.;
const INNER_BORDER: f32 = 2.;
/// `ARC_SIZE`: the focus ring's arc.
pub const ARC_SIZE: f32 = 10.;
/// The icons' size (`AllIcons.General.ArrowDown`, `AllIcons.Actions.Close`): the button's.
const ICON_SIZE: f32 = 16.;

/// `AllIcons.General.ArrowDown`, `AllIcons.Actions.Close` and `CloseHovered`.
const ARROW_DOWN: &str = "expui/general/chevronDown.svg";
const CLOSE: &str = "expui/general/closeSmall.svg";
const CLOSE_HOVERED: &str = "expui/general/closeSmallHovered.svg";

type BoundsHandler = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;
type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A filter: its name, its value when one is set (`isValueSelected`), and what showing its popup
/// and clearing it do.
#[derive(IntoElement)]
pub struct FilterComponent {
    id: ElementId,
    name: SharedString,
    value: Option<SharedString>,
    /// The whole value, which its text may cut (`getToolTipText`).
    tooltip: Option<SharedString>,
    enabled: bool,
    focus: Option<FocusHandle>,
    on_show_popup: Option<BoundsHandler>,
    on_reset: Option<Handler>,
}

impl FilterComponent {
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            value: None,
            tooltip: None,
            enabled: true,
            focus: None,
            on_show_popup: None,
            on_reset: None,
        }
    }

    /// The value the filter is set to (`getCurrentText` with `isValueSelected`), or none.
    pub fn value(mut self, value: Option<SharedString>) -> Self {
        self.value = value;
        self
    }

    pub fn tooltip(mut self, tooltip: Option<SharedString>) -> Self {
        self.tooltip = tooltip;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The component's focus (it is focusable): focused, it shows its ring, Enter and Down show
    /// its popup and the keymap's Delete clears it.
    pub fn track_focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// Shows the popup, given the component's bounds (`setShowPopupAction`).
    pub fn on_show_popup(mut self, handler: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_show_popup = Some(Rc::new(handler));
        self
    }

    /// Clears the filter (`resetFilter`).
    pub fn on_reset(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(handler));
        self
    }

    /// The name label's text (`DrawLabelMode.ALWAYS`): the name, with ": " once a value is set.
    fn name_text(name: &str, selected: bool) -> String {
        if selected { format!("{name}: ") } else { name.to_owned() }
    }

    /// The preferred width (`BoxLayout`): the borders, both labels, the gap and the icon.
    pub fn preferred_width(name: &str, value: Option<&str>, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        2. * (BORDER_SIZE + INNER_BORDER)
            + width(&Self::name_text(name, value.is_some()))
            + value.map_or(0., width)
            + GAP_BEFORE_ARROW
            + ICON_SIZE
    }

    /// The preferred height: the label's (the font's height) or the icon's, and the borders.
    pub fn preferred_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        (metrics.height as f32).max(ICON_SIZE) + 2. * (BORDER_SIZE + INNER_BORDER)
    }
}

impl RenderOnce for FilterComponent {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let selected = self.value.is_some() && self.enabled;
        let dark = theme.is_dark();
        // `setForeground`: the name in the info color and the value in the label's, both in the
        // disabled color when disabled; hovered, the name in the text area's and the value in the
        // text field's, or the label's under a dark theme.
        let label = theme.color_or("Label.foreground", 0xD1D3D9);
        let disabled = theme.color_or("Label.disabledForeground", 0x6F737A);
        let (name_color, value_color) =
            if self.enabled { (theme.color_or("Label.infoForeground", 0x868A91), label) } else { (disabled, disabled) };
        let hovered_name = if dark { label } else { theme.color_or("TextArea.foreground", 0x000000) };
        let hovered_value = if dark { label } else { theme.color_or("TextField.foreground", 0x000000) };
        let focused = self.focus.as_ref().is_some_and(|focus| crate::popup_window::has_focus(focus, window)) && self.enabled;
        let focus_color = theme.color_chain(&["Component.focusedBorderColor", "Component.focusColor"], 0x3574F0);
        let group: SharedString = format!("filter-{:?}", self.id).into();
        let height = metrics.height as f32;
        // The labels' widths are whole, as in Swing, so that the icon is at a whole point.
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let name = Self::name_text(&self.name, self.value.is_some());
        let name_width = java_string_width(&name, &font, size, window);
        let value = self.value.map(|value| (value.to_string(), java_string_width(&value, &font, size, window)));
        // Whether the mouse is over the component (`setOnHoverForeground`).
        let hover_state = window.use_keyed_state(SharedString::from(format!("{group}-hovered")), cx, |_, _| false);
        let is_hovered = *hover_state.read(cx) && self.enabled;
        let text = |text: String, width, color, hovered| {
            div()
                .flex_none()
                .w(width)
                .h(px(height))
                .line_height(px(height))
                .whitespace_nowrap()
                .text_color(if is_hovered { hovered } else { color })
                .child(text)
        };
        let bounds = Rc::new(std::cell::Cell::new(Bounds::default()));
        let painted = bounds.clone();
        let show_popup = self.on_show_popup.clone();
        let (reset, shift_reset) = (self.on_reset.clone(), self.on_reset.clone());
        let enabled = self.enabled;
        // The icon (`InlineIconButton`): the arrow, or the cross, its hovered variant under the
        // mouse; a click clears a set filter, or shows the popup.
        let button_bounds = bounds.clone();
        let button_popup = self.on_show_popup.clone();
        let button_reset = self.on_reset.clone();
        let icons = if selected { (CLOSE, CLOSE_HOVERED) } else { (ARROW_DOWN, ARROW_DOWN) };
        let button_group: SharedString = format!("filter-button-{:?}", self.id).into();
        let button = div()
            .id("filter-button")
            .group(button_group.clone())
            .relative()
            .flex_none()
            .size(px(ICON_SIZE))
            .when(enabled, |button| button.cursor_pointer())
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .group_hover(button_group.clone(), |style| style.invisible())
                    .child(icon(icons.0).disabled(!enabled)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .invisible()
                    .group_hover(button_group, |style| style.visible())
                    .child(icon(icons.1).disabled(!enabled)),
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if !enabled {
                    return;
                }
                if selected {
                    if let Some(reset) = &button_reset {
                        reset(window, cx);
                    }
                } else if let Some(show) = &button_popup {
                    show(button_bounds.get(), window, cx);
                }
            });
        // `updateFilterButton`: a set filter's cross tells how to clear it (`HelpTooltip` with
        // `vcs.log.filter.clear` and the keymap's Delete).
        let button = if selected {
            let shortcut = crate::popup_menu::ActionShortcuts::text("$Delete", cx);
            crate::help_tooltip::HelpTooltip::new("Clear").shortcut(shortcut).install_on(button, "filter-clear-help", window, cx)
        } else {
            button
        };
        let key_popup = self.on_show_popup.clone();
        let key_bounds = bounds.clone();
        let key_reset = self.on_reset.clone();
        let tooltip = self.tooltip.clone().map(|text| {
            // The icon is a component of its own.
            let (component, icon) = (bounds.clone(), px(ICON_SIZE + BORDER_SIZE + INNER_BORDER));
            crate::help_tooltip::HelpTooltip::by_place(move |at, _| (at.x < component.get().size.width - icon).then(|| text.clone()))
        });
        let tooltip_id = ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "tooltip".into());
        let component = div()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .h(px(Self::preferred_height(cx)))
            .p(px(BORDER_SIZE + INNER_BORDER))
            .when(enabled, |component| component.cursor_pointer())
            // `indicateHovering`: the mouse over the component or any of its parts.
            .on_hover(move |hovered, _, cx| {
                hover_state.update(cx, |state, cx| {
                    if *state != *hovered {
                        *state = *hovered;
                        cx.notify();
                    }
                })
            })
            .when_some(self.focus.clone(), |component, focus| {
                component
                    .track_focus(&focus)
                    // `showPopupMenuFromKeyboardAndClearOnDelete`.
                    .on_key_down(move |event, window, cx| {
                        if enabled && matches!(event.keystroke.key.as_str(), "enter" | "down") && !event.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            if let Some(show) = &key_popup {
                                show(key_bounds.get(), window, cx);
                            }
                        }
                    })
                    .on_action(move |action: &crate::PerformAction, window, cx| {
                        if action.id.as_ref() == "$Delete" && enabled {
                            if let Some(reset) = &key_reset {
                                reset(window, cx);
                            }
                        } else {
                            cx.propagate();
                        }
                    })
            })
            .child(gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            // `FilledRoundedBorder` in the focused border color, its ring `BORDER_SIZE` thick.
            .when(focused, |component| {
                component.child(div().absolute().inset_0().rounded(px(ARC_SIZE / 2.)).border(px(BORDER_SIZE)).border_color(focus_color))
            })
            .child(text(name, name_width, name_color, hovered_name))
            .children(value.map(|(value, width)| text(value, width, value_color, hovered_value)))
            .child(div().flex_none().w(px(GAP_BEFORE_ARROW)))
            .child(button)
            // `showPopupMenuOnClick`: a middle click or one with Shift (`UIUtil.isCloseClick`) clears the filter.
            .on_mouse_up(MouseButton::Middle, move |_, window, cx| {
                if enabled && let Some(reset) = &reset {
                    reset(window, cx);
                }
            })
            .map(crate::popup_window::opens_popup)
            .map(crate::press::left_focuses)
            .on_click(move |event, window, cx| {
                if enabled && event.modifiers().shift {
                    if let Some(reset) = &shift_reset {
                        reset(window, cx);
                    }
                } else if enabled
                    && event.standard_click()
                    && let Some(show) = &show_popup
                {
                    show(bounds.get(), window, cx);
                }
            });
        // The tooltip listens to the mouse coming and going too, so it is another element's.
        let owner = div().id(tooltip_id.clone()).flex_none().child(component);
        match tooltip {
            Some(tooltip) => tooltip.install_on(owner, tooltip_id, window, cx),
            None => owner,
        }
    }
}
