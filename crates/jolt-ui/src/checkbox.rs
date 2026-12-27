// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaCheckBoxUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaCheckBoxBorder.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaRadioButtonUI.java
// - platform/util/ui/src/com/intellij/util/ui/ThreeStateCheckBox.java

//! A check box (`DarculaCheckBoxUI`): the theme's 24 pixel box icon at its top left, then the text
//! 4 pixels after it, so 28 pixels in, on a baseline 17 pixels down; 25 pixels tall with insets
//! (4, 4, 4, 0) around the visible box and text. A radio button (`DarculaRadioButtonUI`) is laid
//! out the same way with the theme's radio icons. One with a third state (`ThreeStateCheckBox`), for something of which only a
//! part is on, has a line in its box: a click goes from checked to clear, to the third state, and back to checked.
//!
//! Of the radio buttons of a [`RadioGroup`], Tab reaches the selected one, and the arrow keys select and focus the one before
//! or after it that is enabled, going round.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `CheckBox.iconSize` and `textIconGap`.
pub const ICON_SIZE: f32 = 24.;
pub const TEXT_GAP: f32 = 4.;
pub const HEIGHT: f32 = 25.;
pub const BASELINE: i32 = 17;
/// The insets around the visible box and text (`DarculaCheckBoxBorder`); none at the right when
/// there is text.
pub const INSETS: (f32, f32, f32, f32) = (4., 4., 4., 0.);

/// The box's icon (`LafIconLookup`): checkBox|radio, then [Selected][Focused|Disabled].
pub fn icon_path(radio: bool, checked: bool, enabled: bool, focused: bool) -> String {
    let base = if radio { "radio" } else { "checkBox" };
    let state = match (checked, enabled, focused) {
        (false, false, _) => "Disabled",
        (true, false, _) => "SelectedDisabled",
        (false, true, false) => "",
        (false, true, true) => "Focused",
        (true, true, false) => "Selected",
        (true, true, true) => "SelectedFocused",
    };
    format!("dark/{base}{state}.svg")
}

/// The icon of a box with a third state, none being that one (`JButton.selectedState` of `indeterminate`).
pub fn three_state_icon_path(state: Option<bool>, enabled: bool, focused: bool) -> String {
    match state {
        Some(checked) => icon_path(false, checked, enabled, focused),
        None => icon_path(false, true, enabled, focused).replace("checkBox", "checkBoxIndeterminate"),
    }
}

/// `ThreeStateCheckBox.nextState`: what a click makes of a state, where none is the third one.
pub fn next_state(state: Option<bool>, third_state_enabled: bool) -> Option<bool> {
    match state {
        Some(true) => Some(false),
        Some(false) if third_state_enabled => None,
        Some(false) | None => Some(true),
    }
}

type StateHandler = Rc<dyn Fn(Option<bool>, &mut Window, &mut App) + 'static>;
type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// A radio button of a group that can be selected.
struct Member {
    focus: FocusHandle,
    on_toggle: ToggleHandler,
}

/// The radio buttons of which one is selected (`ButtonGroup`), as they are drawn: made anew each time.
#[derive(Clone, Default)]
pub struct RadioGroup(Rc<RefCell<Vec<Member>>>);

impl RadioGroup {
    /// Selects the button `by` places from the focused one.
    fn step(&self, by: isize, window: &mut Window, cx: &mut App) {
        let next = {
            let members = self.0.borrow();
            let Some(focused) = members.iter().position(|member| member.focus.is_focused(window)) else { return };
            let next = &members[(focused as isize + by).rem_euclid(members.len() as isize) as usize];
            (members.len() > 1).then(|| (next.focus.clone(), next.on_toggle.clone()))
        };
        if let Some((focus, on_toggle)) = next {
            window.focus(&focus, cx);
            on_toggle(true, window, cx);
        }
    }

    fn on_key(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
        let by = match event.keystroke.key.as_str() {
            _ if event.keystroke.modifiers.modified() => return,
            "up" | "left" => -1,
            "down" | "right" => 1,
            _ => return,
        };
        cx.stop_propagation();
        self.step(by, window, cx);
    }
}

#[derive(IntoElement)]
pub struct CheckBox {
    /// Shown with the unported mark (`unported`): it doesn't work yet.
    unported: bool,
    id: ElementId,
    label: SharedString,
    /// The letter of the text that presses it with Alt (`crate::mnemonic`).
    mnemonic: Option<usize>,
    checked: bool,
    /// The box has three states, and is in the third one.
    partly: bool,
    /// What a click on a box with three states makes of it.
    next: Option<Option<bool>>,
    on_state: Option<StateHandler>,
    enabled: bool,
    focused: bool,
    /// `setFocusable`.
    focusable: bool,
    /// The focus handle its owner focuses, if it has one; else the box keeps one of its own.
    focus: Option<FocusHandle>,
    radio: bool,
    group: Option<RadioGroup>,
    /// The text's lines after the first, when it wraps (multi-line `<html>` text).
    more_lines: Vec<SharedString>,
    /// The part of the text in bold (`<b>` in `<html>` text).
    bold: Option<std::ops::Range<usize>>,
    /// The text's color while enabled, where it isn't the theme's (`setForeground`).
    color: Option<gpui::Hsla>,
    /// Text after the label in a color of its own (`<font color>` in `<html>` text).
    note: Option<(SharedString, gpui::Hsla)>,
    on_toggle: Option<ToggleHandler>,
}

impl CheckBox {
    /// Marks the control as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// Marks the control as unported when `unported` holds.
    pub fn unported_when(mut self, unported: bool) -> Self {
        self.unported |= unported;
        self
    }

    /// `label` may have a mnemonic in it (`crate::mnemonic::MNEMONIC`).
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        let (label, mnemonic) = crate::mnemonic::split(label.into());
        Self {
            unported: false,
            id: id.into(),
            label,
            mnemonic,
            checked,
            partly: false,
            next: None,
            on_state: None,
            enabled: true,
            focused: false,
            focusable: true,
            focus: None,
            radio: false,
            group: None,
            more_lines: Vec::new(),
            bold: None,
            color: None,
            note: None,
            on_toggle: None,
        }
    }

    /// A box with three states, none being the third one (`State.DONT_CARE`); [`CheckBox::on_state`] hears what the user makes
    /// of it.
    pub fn three_state(id: impl Into<ElementId>, label: impl Into<SharedString>, state: Option<bool>) -> Self {
        Self { partly: state.is_none(), next: Some(next_state(state, true)), ..Self::new(id, label, state == Some(true)) }
    }

    /// `setThirdStateEnabled(false)`: the user only gets from the third state to the others.
    pub fn without_third_state(mut self) -> Self {
        let state = (!self.partly).then_some(self.checked);
        self.next = Some(next_state(state, false));
        self
    }

    /// Hears what the user makes of a box with three states.
    pub fn on_state(mut self, handler: impl Fn(Option<bool>, &mut Window, &mut App) + 'static) -> Self {
        self.on_state = Some(Rc::new(handler));
        self
    }

    /// A radio button: selecting it reports `true`; a selected one does not report.
    pub fn radio(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Self {
        Self { radio: true, ..Self::new(id, label, selected) }
    }

    /// Makes a radio button one of `group`, after those drawn before it.
    pub fn in_group(mut self, group: &RadioGroup) -> Self {
        self.group = Some(group.clone());
        self
    }

    /// Text wrapped to lines (`<html>` text): the lines after the first, under it.
    pub fn more_lines(mut self, lines: Vec<SharedString>) -> Self {
        self.more_lines = lines;
        self
    }

    /// Shows `range` of the text in bold (`<html>` text with `<b>`).
    pub fn bold(mut self, range: std::ops::Range<usize>) -> Self {
        self.bold = Some(range);
        self
    }

    /// Shows the text in a color of its own (`setForeground`), or in the theme's; a disabled box's is always the theme's.
    pub fn color(mut self, color: Option<gpui::Hsla>) -> Self {
        self.color = color;
        self
    }

    /// Adds `text` in `color` after the label (`<html>` text with `<font color>`).
    pub fn note(mut self, text: impl Into<SharedString>, color: gpui::Hsla) -> Self {
        self.note = Some((text.into(), color));
        self
    }

    /// The preferred width with `range` of the text in bold.
    pub fn width_with_bold(label: &str, range: std::ops::Range<usize>, window: &Window, cx: &App) -> f32 {
        let last = Self::pieces(label, Some(range), window, cx).pop();
        ICON_SIZE + TEXT_GAP + last.map_or(0., |(_, _, x, width)| x + width)
    }

    /// The text in pieces of one weight, each with its place and width (an HTML view's glyph
    /// views, each measured by itself).
    fn pieces(
        label: &str,
        bold: Option<std::ops::Range<usize>>,
        window: &Window,
        cx: &App,
    ) -> Vec<(SharedString, gpui::FontWeight, f32, f32)> {
        let theme = cx.theme();
        let bold = bold.unwrap_or(label.len()..label.len());
        let mut x = 0.;
        [
            (0..bold.start, gpui::FontWeight::NORMAL),
            (bold.clone(), gpui::FontWeight::BOLD),
            (bold.end..label.len(), gpui::FontWeight::NORMAL),
        ]
        .into_iter()
        .filter(|(range, _)| !range.is_empty())
        .map(|(range, weight)| {
            let font = gpui::Font { weight, ..crate::fonts::ui_font(&theme.ui_font_family) };
            let text = &label[range];
            let width = f32::from(java_string_width(text, &font, theme.ui_font_size, window));
            let piece = (SharedString::from(text.to_owned()), weight, x, width);
            x += width;
            piece
        })
        .collect()
    }

    /// The height with `lines` of text: one line's is the icon's, more lines' their text inside
    /// the insets.
    pub fn height(lines: usize, cx: &App) -> f32 {
        if lines <= 1 {
            return HEIGHT;
        }
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        INSETS.0 + lines as f32 * metrics.height as f32 + INSETS.2
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the focused icon whether or not the box has the focus.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    /// `setFocusable(false)`: neither Tab nor a click focuses it.
    pub fn unfocusable(mut self) -> Self {
        self.focusable = false;
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// The preferred width: the icon, the gap and the text.
    pub fn width(label: &str, window: &impl crate::text_metrics::TextSource, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        ICON_SIZE + TEXT_GAP + f32::from(java_string_width(&crate::mnemonic::without_marker(label), &font, theme.ui_font_size, window))
    }
}

impl CheckBox {
    fn render_inner(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // A `JCheckBox` takes the focus as a button does (`crate::button`): Tab reaches it, a press
        // focuses it, Space toggles it; Swing has no focus owner in an inactive window.
        let focus = crate::button::take_focus(&self.id, self.focus.clone(), self.enabled && self.focusable, window, cx);
        let group = self.group.take();
        let is_tab_stop = group.is_none() || self.checked;
        let focus = focus.map(|focus| focus.tab_stop(is_tab_stop));
        let focused = self.focused || (focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active());
        let mut pieces: Vec<_> = Self::pieces(&self.label, self.bold.clone(), window, cx).into_iter().map(|piece| (piece, None)).collect();
        if let Some((text, color)) = &self.note {
            let start = pieces.last().map_or(0., |((_, _, x, width), _)| x + width);
            let note = Self::pieces(text, None, window, cx).into_iter();
            pieces.extend(note.map(|(text, weight, x, width)| ((text, weight, start + x, width), Some(*color))));
        }
        let width = ICON_SIZE + TEXT_GAP + pieces.last().map_or(0., |((_, _, x, width), _)| x + width);
        let theme = cx.theme();
        let icon = match self.partly {
            true => three_state_icon_path(None, self.enabled, focused),
            false => icon_path(self.radio, self.checked, self.enabled, focused),
        };
        let color = match self.enabled {
            true => self.color.unwrap_or_else(|| theme.color_or("CheckBox.foreground", 0xD1D3D9)),
            false => theme.color_or("CheckBox.disabledText", 0x4C4F56),
        };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        // `DarculaCheckBoxUI`: multi-line text goes at the icon's top (`verticalTextPosition TOP`),
        // and the two are centered in the box less its insets, which the text fills; one line is
        // shorter than the icon, which then starts at the box's top.
        let lines = 1 + self.more_lines.len();
        let icon_top = if lines > 1 { INSETS.0 } else { 0. };
        let line_height = metrics.height as f32;
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let more = self.more_lines.into_iter().enumerate().map(|(index, line)| {
            div()
                .absolute()
                .left(px(ICON_SIZE + TEXT_GAP))
                .top(metrics.top_for_baseline(BASELINE + ((index + 1) as f32 * line_height) as i32))
                .h(metrics.line_height())
                .line_height(metrics.line_height())
                .font(font.clone())
                .text_size(size)
                .text_color(color)
                .whitespace_nowrap()
                .child(line)
        });
        let underline = self.mnemonic.filter(|_| crate::mnemonic::shows_letters(window, cx)).and_then(|index| {
            let place = (ICON_SIZE + TEXT_GAP, BASELINE as f32);
            crate::mnemonic::label_line(&self.label, index, place, (&font, size, color), window)
        });
        let press: Option<crate::mnemonic::Press> = match (self.next.zip(self.on_state.clone()), self.on_toggle.clone()) {
            _ if !self.enabled => None,
            (Some((next, handler)), _) => Some(Rc::new(move |window, cx| handler(next, window, cx))),
            (None, Some(handler)) => {
                // One that is selected in its group stays so.
                let (checked, stays) = (self.checked, self.radio && self.checked);
                Some(Rc::new(move |window, cx| {
                    if !stays {
                        handler(!checked, window, cx);
                    }
                }))
            }
            (None, None) => None,
        };
        let mut check = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(Self::height(lines, cx)))
            .child(div().absolute().left_0().top(px(icon_top)).child(crate::icon(icon).size(px(ICON_SIZE))))
            .children(more)
            .children(underline)
            .children(pieces.into_iter().map(|((text, weight, x, _), own_color)| {
                div()
                    .absolute()
                    .left(px(ICON_SIZE + TEXT_GAP + x))
                    .top(metrics.top_for_baseline(BASELINE))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(gpui::Font { weight, ..crate::fonts::ui_font(&theme.ui_font_family) })
                    .text_size(theme.ui_font_size)
                    .text_color(own_color.unwrap_or(color))
                    .whitespace_nowrap()
                    .child(text)
            }));
        check = crate::mnemonic::install(check, &self.id, (&self.label, self.mnemonic), focus.as_ref(), press, window, cx);
        check = match focus {
            Some(focus) => {
                if let Some((group, on_toggle)) = group.zip(self.on_toggle.clone()) {
                    group.0.borrow_mut().push(Member { focus: focus.clone(), on_toggle });
                    check = check.on_key_down(move |event, window, cx| group.on_key(event, window, cx));
                }
                crate::button::takes_arrows(crate::button::with_focus(check, focus, None))
            }
            None => check.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        };
        if self.enabled
            && let Some((next, handler)) = self.next.zip(self.on_state)
        {
            check = check.on_click(move |_, window, cx| handler(next, window, cx));
        } else if self.enabled
            && !(self.radio && self.checked)
            && let Some(handler) = self.on_toggle
        {
            let checked = self.checked;
            check = check.on_click(move |_, window, cx| handler(!checked, window, cx));
        }
        check
    }
}

impl RenderOnce for CheckBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unported = self.unported;
        let element = self.render_inner(window, cx).into_any_element();
        crate::unported::wrap(element, unported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_goes_through_three_states() {
        assert_eq!(next_state(Some(true), true), Some(false));
        assert_eq!(next_state(Some(false), true), None);
        assert_eq!(next_state(None, true), Some(true));
        assert_eq!(next_state(Some(false), false), Some(true));
        assert_eq!(next_state(None, false), Some(true), "the third state is left but not reached");
    }

    #[test]
    fn every_state_has_an_icon() {
        for state in [Some(true), Some(false), None] {
            for (enabled, focused) in [(true, false), (true, true), (false, false)] {
                let path = three_state_icon_path(state, enabled, focused);
                assert!(jolt_icons::load(&path, true).is_some(), "missing {path}");
            }
        }
    }
}
