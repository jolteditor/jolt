// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/dsl/builder/SegmentedButton.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/SegmentedButtonComponent.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/SegmentedButtonToolbar.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/SegmentedButtonImpl.kt

//! A segmented button (`SegmentedButtonComponent`): a few choices in a row, of which one is selected. Each segment is a button
//! with an icon, a text or both (`ActionButtonWithText` with `SegmentedButtonLook`), inside a rounded outline, with a frame
//! around the selected one painted over them. Tab reaches the whole of it, and Left and Right select the segment before or after;
//! a press selects a segment without focusing it.
//!
//! [`SegmentedChoice`] is the one for forms (`Row.segmentedButton`): with more than a few choices it is a combo box instead.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};

use crate::combo_box::{ComboBox, ComboBoxEvent, ItemStyle};
use crate::darcula::{BW, LW};
use crate::form::{Outline, outline_ring, text_at};
use crate::help_tooltip::HelpTooltip;
use crate::java2d::{fill_even_odd, fill_even_odd_gradient, round_rectangle};
use crate::popup_menu::ActionKeystrokes;
use crate::text_metrics::integer_string_width;
use crate::{ActiveTheme, FontMetrics, icon};

/// `IntelliJSpacingConfiguration`'s gaps around a segment's content.
const HORIZONTAL_GAP: f32 = 12.;
const VERTICAL_GAP: f32 = 3.;
/// `ActionButtonWithText.getMargins`: `JBUI.insets(0, BUTTONS_GAP)`.
const BUTTONS_GAP: f32 = 4.;
/// `ActionButtonWithText.ICON_TEXT_SPACE`.
const ICON_TEXT_SPACE: f32 = 2.;
const ICON_SIZE: f32 = 16.;
/// `SegmentedButtonBorder.getBorderInsets`: `BW + LW`.
const INSETS: f32 = BW + LW;

/// A segment (`SegmentedButton.ItemPresentation`).
#[derive(Clone, Default)]
pub struct Segment {
    text: Option<SharedString>,
    icon: Option<SharedString>,
    help: Option<HelpTooltip>,
    disabled: bool,
    unported: bool,
}

impl Segment {
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self { text: Some(text.into()), ..Self::default() }
    }

    pub fn icon(icon: impl Into<SharedString>) -> Self {
        Self { icon: Some(icon.into()), ..Self::default() }
    }

    /// Shows `icon` before the text.
    pub fn with_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Its tooltip (`toolTipText`).
    pub fn help(mut self, help: HelpTooltip) -> Self {
        self.help = Some(help);
        self
    }

    /// One that isn't enabled can't be pressed.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.disabled = !enabled;
        self
    }

    /// Shows but does nothing yet (the unported mark).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// The icon, the gap and the text side by side, as wide as `layout` makes them.
    fn content_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let text = self.text.as_ref().map_or(0., |text| {
            f32::from(integer_string_width(text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window))
        });
        let icon = if self.icon.is_some() { ICON_SIZE } else { 0. };
        icon + text + if self.icon.is_some() && self.text.is_some() { ICON_TEXT_SPACE } else { 0. }
    }

    /// `SegmentedButton.getPreferredSize`: the content in its margins with the spacing's gaps either side, at least the
    /// button's minimum height less 2.
    fn size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let minimum = f32::from(theme.size("Button.minimumSize", jolt_theme::Size { width: 72, height: 24 }).height);
        let text = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let height = match (&self.icon, &self.text) {
            (Some(_), None) => ICON_SIZE,
            (None, _) => text,
            (Some(_), Some(_)) => text.max(ICON_SIZE),
        };
        (self.content_width(window, cx) + 2. * BUTTONS_GAP + 2. * HORIZONTAL_GAP, (height + 2. * VERTICAL_GAP).max(minimum - 2.))
    }
}

pub type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The segments under the mouse and pressed.
#[derive(Default)]
struct Mouse {
    hovered: Option<usize>,
    pressed: Option<usize>,
}

#[derive(IntoElement)]
pub struct SegmentedButton {
    id: SharedString,
    segments: Vec<Segment>,
    selected: Option<usize>,
    enabled: bool,
    outline: Option<Outline>,
    focusable: bool,
    focus: Option<FocusHandle>,
    width: Option<f32>,
    on_select: Option<OnSelect>,
}

impl SegmentedButton {
    pub fn new(id: impl Into<SharedString>, segments: Vec<Segment>, selected: Option<usize>) -> Self {
        Self { id: id.into(), segments, selected, enabled: true, outline: None, focusable: true, focus: None, width: None, on_select: None }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Its validation state (`JComponent.outline`).
    pub fn outline(mut self, outline: Option<Outline>) -> Self {
        self.outline = outline;
        self
    }

    /// Never takes the focus (`setFocusable(false)`).
    pub fn unfocusable(mut self) -> Self {
        self.focusable = false;
        self
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    /// As wide as its place (`align(AlignX.FILL)`): the segments share the room beyond what they need.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Hears which segment the user selects in place of the selected one.
    pub fn on_select(mut self, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(on_select));
        self
    }

    /// Its segments in a row in the border's insets, all as tall as the tallest.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let sizes = self.segments.iter().map(|segment| segment.size(window, cx));
        let (width, height) = sizes.fold((0., 0f32), |(width, height), (w, h)| (width + w, height.max(h)));
        (width + 2. * INSETS, height + 2. * INSETS)
    }

    /// `DslComponentProperty.VISUAL_PADDINGS`: `BW` all round.
    pub const VISUAL_PADDING: f32 = BW;
}

/// `ColumnsSizeCalculator.calculateResizedWidths`: columns that take equal parts of the room beyond (or missing from) `widths` in a
/// row `room` wide, in whole pixels, the later ones what is left over.
fn resized(mut widths: Vec<f32>, room: f32) -> Vec<f32> {
    let mut extra = room - widths.iter().sum::<f32>();
    let count = widths.len();
    for (index, width) in widths.iter_mut().enumerate() {
        let part = (extra / (count - index) as f32).trunc();
        extra -= part;
        *width += part;
    }
    widths
}

/// Whether a key is one of the action `id`'s, or the key `plain` where there is no keymap.
fn moves(id: &str, plain: &str, event: &KeyDownEvent, cx: &App) -> bool {
    match cx.has_global::<ActionKeystrokes>() {
        true => ActionKeystrokes::matches(id, &event.keystroke, cx),
        false => event.keystroke.key == plain && !event.keystroke.modifiers.modified(),
    }
}

/// `moveSelection`: the segment `by` places from the selected one, or the first without one. It stops at the ends, and takes
/// disabled segments too.
fn moved(selected: Option<usize>, by: isize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(selected.map_or(0, |selected| selected.saturating_add_signed(by).min(last)))
}

impl RenderOnce for SegmentedButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (preferred, height) = self.preferred_size(window, cx);
        let width = self.width.unwrap_or(preferred);
        let segment_height = height - 2. * INSETS;
        let id = ElementId::from(self.id.clone());
        let focus = crate::button::take_focus(&id, self.focus, self.focusable && self.enabled, window, cx);
        // Swing has no focus owner in an inactive window.
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let mouse = window.use_keyed_state(SharedString::from(format!("{}-mouse", self.id)), cx, |_, _| Mouse::default());
        let (hovered, pressed) = (mouse.read(cx).hovered, mouse.read(cx).pressed);
        let widths = resized(self.segments.iter().map(|segment| segment.size(window, cx).0).collect(), width - 2. * INSETS);
        let theme = cx.theme();
        // `DarculaUIUtil.BUTTON_ARC`.
        let arc = theme.int("Button.arc", 6) as f32;
        // `getSegmentedButtonBorderPaint`: from the top down, or in one color.
        let borders = |start: &str, end: &str| match (self.enabled, focused) {
            (false, _) => (theme.color_or("Button.disabledBorderColor", 0xCFCFCF), theme.color_or("Button.disabledBorderColor", 0xCFCFCF)),
            (true, true) => (theme.color_or("Button.focusedBorderColor", 0x87AFDA), theme.color_or("Button.focusedBorderColor", 0x87AFDA)),
            (true, false) => (theme.color_or(start, 0xBFBFBF), theme.color_or(end, 0xB8B8B8)),
        };
        let outline = borders("Button.startBorderColor", "Button.endBorderColor");
        let frame = borders("SegmentedButton.selectedStartBorderColor", "SegmentedButton.selectedEndBorderColor");
        let ring_color = outline_ring(self.outline, focused, cx);
        // `SegmentedButtonLook.getStateBackground`.
        let hover = theme.color_or("ActionButton.hoverBackground", 0x393B40);
        let pushed = match focused {
            true => theme.color_or("SegmentedButton.focusedSelectedButtonColor", 0xDAE4ED),
            false => theme.color_or("SegmentedButton.selectedButtonColor", 0x555A5C),
        };
        let background = |index: usize, segment: &Segment| {
            // `ActionButton.getPopState`: while a segment is pressed, the others don't react to the mouse.
            let under_mouse = hovered == Some(index) && pressed.is_none_or(|pressed| pressed == index);
            match self.enabled && !segment.disabled {
                false => None,
                true if self.selected == Some(index) || (under_mouse && pressed.is_some()) => Some(pushed),
                true => under_mouse.then_some(hover),
            }
        };
        // Each segment's place, width and background.
        let mut x = INSETS;
        let mut places = Vec::new();
        for (index, (segment, width)) in self.segments.iter().zip(&widths).enumerate() {
            places.push((x, *width, background(index, segment)));
            x += width;
        }
        let selected_place = self.selected.and_then(|index| places.get(index)).map(|(x, width, _)| (*x, *width));
        let backgrounds = places.clone();
        let painter = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let gradient = |(start, end): (gpui::Hsla, gpui::Hsla)| ((start, y), (end, y + height));
                // `paintBorder`: a ring `LW` wide.
                let ring = |rx: f32, ry: f32, rw: f32, rh: f32| {
                    let mut path = round_rectangle(rx, ry, rw, rh, arc, arc);
                    let inner = (arc - LW).max(0.);
                    path.extend(round_rectangle(rx + LW, ry + LW, rw - 2. * LW, rh - 2. * LW, inner, inner));
                    path
                };
                // `SegmentedButtonBorder`: the outline `BW` in, or `DarculaUIUtil.paintOutlineBorder` in its place.
                match ring_color {
                    Some(color) => fill_even_odd(&crate::darcula::do_paint(x, y, width, height, arc, BW), color, bounds, window, cx),
                    None => {
                        let (start, end) = gradient(outline);
                        fill_even_odd_gradient(&ring(x + BW, y + BW, width - 2. * BW, height - 2. * BW), start, end, bounds, window, cx);
                    }
                }
                // The segments' backgrounds (`IdeaActionButtonLook.paintLookBackground`).
                for (left, width, background) in &backgrounds {
                    if let Some(color) = background {
                        fill_even_odd(&round_rectangle(x + left, y + INSETS, *width, segment_height, arc, arc), *color, bounds, window, cx);
                    }
                }
                // The selected segment's frame, painted over the children, a pixel out.
                if let Some((left, width)) = selected_place {
                    let (start, end) = gradient(frame);
                    let r = ring(x + left - LW, y + INSETS - LW, width + 2. * LW, segment_height + 2. * LW);
                    fill_even_odd_gradient(&r, start, end, bounds, window, cx);
                }
            },
        )
        .absolute()
        .size_full();
        let (count, selected) = (self.segments.len(), self.selected);
        let mut row = div().absolute().left(px(INSETS)).top(px(INSETS)).flex();
        for (index, segment) in self.segments.into_iter().enumerate() {
            let enabled = self.enabled && !segment.disabled;
            let content = Self::content(&segment, enabled, widths[index], segment_height, window, cx);
            let state = mouse.clone();
            // The hover is tracked on an inner element: the tooltip takes the segment's own.
            let inner =
                div().id(SharedString::from(format!("{}-{index}-hover", self.id))).relative().size_full().children(content).on_hover(
                    move |over: &bool, _, cx| {
                        state.update(cx, |mouse, cx| {
                            if *over {
                                mouse.hovered = Some(index);
                            } else if mouse.hovered == Some(index) {
                                mouse.hovered = None;
                            }
                            cx.notify();
                        })
                    },
                );
            let mut button =
                div().id(SharedString::from(format!("{}-{index}", self.id))).w(px(widths[index])).h(px(segment_height)).child(inner);
            if enabled {
                let press = |pressed: Option<usize>| {
                    let mouse = mouse.clone();
                    move |cx: &mut App| {
                        mouse.update(cx, |mouse, cx| {
                            mouse.pressed = pressed;
                            cx.notify();
                        })
                    }
                };
                let (down, up, out) = (press(Some(index)), press(None), press(None));
                button = button
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| down(cx))
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| up(cx))
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| out(cx));
            }
            if let Some(on_select) = self.on_select.clone().filter(|_| enabled && selected != Some(index)) {
                button = button.on_click(move |_, window, cx| on_select(index, window, cx));
            }
            if segment.unported {
                button = crate::unported::Unported::unported(button.relative());
            }
            row = row.child(match segment.help {
                Some(help) => help.install_on(button, SharedString::from(format!("{}-{index}-help", self.id)), window, cx),
                None => button,
            });
        }
        let mut whole = div().id(id).relative().flex_none().w(px(width)).h(px(height)).child(painter).child(row);
        // Only the keyboard focuses it: neither it nor its segments (`ActionButton`) take the focus when pressed.
        whole = whole.on_any_mouse_down(|_, window, _| window.prevent_default());
        if let Some(focus) = focus {
            let on_select = self.on_select;
            whole = whole.track_focus(&focus).on_key_down(move |event: &KeyDownEvent, window, cx| {
                // `SegmentedButton-left` and `-right`, which have the shortcuts of `EditorLeft` and `EditorRight`.
                let by = match () {
                    _ if moves("EditorLeft", "left", event, cx) => -1,
                    _ if moves("EditorRight", "right", event, cx) => 1,
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(index) = moved(selected, by, count).filter(|index| Some(*index) != selected)
                    && let Some(on_select) = &on_select
                {
                    on_select(index, window, cx);
                }
            });
        }
        whole
    }
}

impl SegmentedButton {
    /// A segment's icon and text (`ActionButtonWithText.paintComponent`), where `SwingUtilities.layoutCompoundLabel` puts them:
    /// centered in the button less its margins, by halves rounded down.
    fn content(segment: &Segment, enabled: bool, width: f32, height: f32, window: &Window, cx: &App) -> Vec<gpui::AnyElement> {
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let half = |length: f32| (length / 2.).floor();
        let left = BUTTONS_GAP + half(width - 2. * BUTTONS_GAP) - half(segment.content_width(window, cx));
        // The icon's top and the text's, each from the icon's top.
        let icon_height = if segment.icon.is_some() { ICON_SIZE } else { 0. };
        let text_height = if segment.text.is_some() { metrics.height as f32 } else { 0. };
        let text_top = half(icon_height) - half(text_height);
        let (top, bottom) = (text_top.min(0.), (text_top + text_height).max(icon_height));
        let shift = half(height) - (top + half(bottom - top));
        let mut content = Vec::new();
        if let Some(path) = &segment.icon {
            let icon = icon(path.clone()).size(px(ICON_SIZE)).disabled(!enabled);
            content.push(div().absolute().left(px(left)).top(px(shift)).child(icon).into_any_element());
        }
        if let Some(text) = &segment.text {
            let x = left + if segment.icon.is_some() { ICON_SIZE + ICON_TEXT_SPACE } else { 0. };
            let color = match enabled {
                true => theme.color_or("Label.foreground", 0xD1D3D9),
                // `NamedColorUtil.getInactiveTextColor`.
                false => theme.color_or("Component.infoForeground", 0x73767C),
            };
            let text = text_at(text.clone(), x, (shift + text_top) as i32 + metrics.ascent, size, color, cx);
            content.push(text.font(crate::fonts::painter_font(&theme.ui_font_family)).into_any_element());
        }
        content
    }
}

/// The user has selected this segment.
pub struct SegmentSelected(pub usize);

/// A form's segmented button (`Row.segmentedButton`): a [`SegmentedButton`], or a combo box as wide as its widest item where
/// there are more choices than a row of buttons should have.
pub struct SegmentedChoice {
    id: SharedString,
    segments: Vec<Segment>,
    selected: Option<usize>,
    enabled: bool,
    combo: Option<Entity<ComboBox>>,
}

impl EventEmitter<SegmentSelected> for SegmentedChoice {}

impl SegmentedChoice {
    /// `SegmentedButton.DEFAULT_MAX_BUTTONS_COUNT`.
    pub const MAX_BUTTONS: usize = 6;

    pub fn new(id: impl Into<SharedString>, segments: Vec<Segment>, selected: Option<usize>, cx: &mut Context<Self>) -> Self {
        Self::with_most_buttons(id, segments, selected, Self::MAX_BUTTONS, cx)
    }

    /// A combo box from more than `most` choices on (`maxButtonsCount`).
    pub fn with_most_buttons(
        id: impl Into<SharedString>,
        segments: Vec<Segment>,
        selected: Option<usize>,
        most: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let combo = (segments.len() > most).then(|| {
            let texts = segments.iter().map(|segment| segment.text.clone().unwrap_or_default()).collect();
            let combo = cx.new(|cx| {
                let mut combo = ComboBox::new(texts, selected.unwrap_or(0), cx);
                combo.set_list_popup();
                combo.set_may_be_narrow();
                combo.set_icons(segments.iter().map(|segment| segment.icon.clone()).collect(), cx);
                let styles = segments.iter().map(|segment| ItemStyle {
                    disabled: segment.disabled,
                    tooltip: segment.help.as_ref().map(HelpTooltip::title_text),
                    ..ItemStyle::default()
                });
                combo.set_styles(styles.collect(), cx);
                combo
            });
            cx.subscribe(&combo, |this, _, event, cx| {
                let ComboBoxEvent::Changed(index) = *event;
                this.choose(index, cx);
            })
            .detach();
            combo
        });
        Self { id: id.into(), segments, selected, enabled: true, combo }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Selects the segment `index`, unless it is disabled.
    pub fn set_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.segments.get(index).is_none_or(|segment| segment.disabled) {
            return;
        }
        self.selected = Some(index);
        if let Some(combo) = &self.combo {
            combo.update(cx, |combo, cx| combo.set_selected(index, cx));
        }
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        if let Some(combo) = &self.combo {
            combo.update(cx, |combo, cx| combo.set_enabled(enabled, cx));
        }
        cx.notify();
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        cx.emit(SegmentSelected(index));
        cx.notify();
    }
}

impl Render for SegmentedChoice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.combo {
            Some(combo) => combo.clone().into_any_element(),
            None => {
                let this = cx.weak_entity();
                SegmentedButton::new(self.id.clone(), self.segments.clone(), self.selected)
                    .enabled(self.enabled)
                    .on_select(move |index, _, cx| {
                        let _ = this.update(cx, |this, cx| this.choose(index, cx));
                    })
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    #[test]
    fn the_arrows_stop_at_the_ends() {
        assert_eq!(moved(None, 1, 3), Some(0));
        assert_eq!(moved(Some(0), -1, 3), Some(0));
        assert_eq!(moved(Some(1), 1, 3), Some(2));
        assert_eq!(moved(Some(2), 1, 3), Some(2));
        assert_eq!(moved(None, 1, 0), None);
    }

    #[test]
    fn segments_share_the_extra_room() {
        assert_eq!(resized(vec![50., 60., 40.], 150.), [50., 60., 40.]);
        assert_eq!(resized(vec![50., 60., 40.], 161.), [53., 64., 44.]);
        assert_eq!(resized(vec![50., 60., 40.], 142.), [48., 57., 37.]);
    }

    #[gpui::test]
    fn the_keymaps_caret_keys_select(cx: &mut TestAppContext) {
        let (choice, mut cx) = choice(3, cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.set_global(ActionKeystrokes(Rc::new(|id| match id {
                "EditorRight" => vec!["right".into(), "ctrl-f".into()],
                _ => Vec::new(),
            })));
            window.focus_next(cx);
        });
        cx.simulate_keystrokes("ctrl-f");
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(1));
        cx.simulate_keystrokes("left");
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(1), "the keymap has no key for it");
    }

    fn choice(count: usize, cx: &mut TestAppContext) -> (Entity<SegmentedChoice>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        cx.add_window_view(|_, cx| {
            let segments = (0..count).map(|index| Segment::text(format!("Choice {index}")).enabled(index != 2)).collect();
            SegmentedChoice::new("choice", segments, Some(0), cx)
        })
    }

    #[gpui::test]
    fn a_click_selects_and_does_not_focus(cx: &mut TestAppContext) {
        let (choice, mut cx) = choice(3, cx);
        let cx = &mut cx;
        let width = cx.update(|window, cx| choice.read(cx).segments[0].size(window, cx).0);
        let click = |index: f32, cx: &mut VisualTestContext| {
            cx.simulate_click(point(px(INSETS + (index + 0.5) * width), px(INSETS + 5.)), Modifiers::default());
        };
        click(1., cx);
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(1));
        assert!(cx.update(|window, cx| window.focused(cx).is_none()), "only Tab focuses it");
        click(2., cx);
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(1), "a disabled one can't be pressed");
        cx.update(|window, cx| window.focus_next(cx));
        cx.simulate_keystrokes("left");
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(0));
        cx.simulate_keystrokes("right right");
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(2), "the arrows select a disabled one, as in IntelliJ");
    }

    #[gpui::test]
    fn many_choices_make_a_combo_box(cx: &mut TestAppContext) {
        let (choice, mut cx) = choice(SegmentedChoice::MAX_BUTTONS + 1, cx);
        let cx = &mut cx;
        assert!(choice.read_with(cx, |choice, _| choice.combo.is_some()));
        choice.update(cx, |choice, cx| choice.set_selected(2, cx));
        assert_eq!(choice.read_with(cx, |choice, _| choice.selected()), Some(0), "a disabled one can't be chosen");
        choice.update(cx, |choice, cx| choice.set_selected(3, cx));
        assert_eq!(choice.read_with(cx, |choice, cx| choice.combo.as_ref().map(|combo| combo.read(cx).selected())), Some(3));
    }
}
