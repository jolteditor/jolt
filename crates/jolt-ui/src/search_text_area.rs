// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/SearchTextArea.java.

//! A search field laid out as `SearchTextArea` lays one out on a single line: in its border, the
//! history button at the left (`createHistoryButtonBorder`), the text 3 pixels on
//! (`BorderLayout(3, 0)`), then the icons panel, which keeps room for the clear button and the new
//! line button whether or not the clear button shows (`updateIconsLayout`), and the extra actions
//! in a grid (`setExtraActions`).

use crate::action_button::ActionButton;
use crate::scrollbar;
use crate::text_field::TextField;
use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, Window, div, px,
};
use std::{cell::Cell, rc::Rc};

/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`: the field's buttons (`MyActionButton`).
pub const BUTTON: f32 = 22.;
/// `BorderLayout(JBUIScale.scale(3), 0)`.
const GAP: f32 = 3.;
/// The icons panel's `emptyRight(8)` in the New UI.
const ICONS_RIGHT: f32 = 8.;
/// The extra actions' grid: `GridLayout(1, n, 4, 0)` in `emptyRight(2)`.
const EXTRA_GAP: f32 = 4.;
const EXTRA_RIGHT: f32 = 2.;
/// The text pane's border (`EMPTY_SCROLL_BORDER`: `empty(2, 0, 2, 2)`).
const SCROLL_TOP: f32 = 2.;
const SCROLL_RIGHT: f32 = 2.;
const SCROLL_BOTTOM: f32 = 2.;

/// `SearchReplaceComponent.SEARCH_FIELD_EMPTY_INSETS`: around the find bar's ring.
const SEARCH_FIELD_EMPTY_INSETS: f32 = 3.;

/// The field's frame: its border's insets (`getBorderInsets`).
#[derive(Clone, Copy)]
pub struct Frame {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

/// How the field's border paints its ring.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FieldBorder {
    /// `DarculaTextBorder.paintDarculaSearchArea` (Find in Files): inside the field less a pixel
    /// all round; focused, the focus ring there, `BW` (2) wide; then the outline `BW` further
    /// in, a pixel wide, in `getOutlineColor`.
    SearchArea,
    /// `DarculaNewUIUtil.paintComponentBorder` inside the find bar's empty insets (3): focused,
    /// the focus ring a pixel out from them, two wide; else the outline on them, one wide.
    Component,
}

/// The field's layout in the theme: `setIslandsEnabled` (the find bar in Islands) moves the
/// history button, the icons and the text up a pixel.
#[derive(Clone, Copy)]
pub struct Style {
    pub islands: bool,
    pub border: FieldBorder,
    /// Whether the icons panel keeps the clear button's room while the button is hidden:
    /// `updateIconsLayout` sizes the panel with both buttons when their visibility changes, and
    /// with the buttons it holds on any other call.
    pub reserve_clear: bool,
    /// It has the button for a new line (`SearchReplaceComponent.withNewLineButton`).
    pub new_line: bool,
}

/// The rows a field shows, and the scroll bars it needs.
#[derive(Clone, Copy, Default)]
pub struct Rows {
    pub height: f32,
    /// The text area's insets above and below the rows.
    insets: (f32, f32),
    vertical_bar: bool,
    horizontal_bar: bool,
}

impl Rows {
    /// `field`'s rows, each `line_height`, its widest line `text` wide in a viewport `viewport` wide.
    ///
    /// `JBScrollPane.Layout.preferredLayoutSize` makes room for a bar once the text is larger than the viewport
    /// (`tracksViewportWidth`), though an overlay bar takes none in the layout.
    pub fn new(field: &TextField, style: Style, line_height: f32, text: f32, viewport: f32, cx: &App) -> Self {
        /// `ide.find.max.rows`.
        const MAX_ROWS: usize = 3;
        let lines = field.line_count();
        // The text area's border.
        let insets = if cfg!(target_os = "macos") {
            if style.islands { (1., 0.) } else { (3., 2.) }
        } else {
            let dark = crate::ActiveTheme::theme(cx).is_dark();
            (if line_height <= 16. { 2. } else { 1. }, if lines > 1 { 2. } else { f32::from(u8::from(dark)) })
        };
        Self { height: lines.min(MAX_ROWS) as f32 * line_height, insets, vertical_bar: lines > MAX_ROWS, horizontal_bar: text > viewport }
    }

    /// The room a vertical bar adds to the field's preferred width.
    pub fn bar_width(&self) -> f32 {
        if self.vertical_bar { f32::from(scrollbar::THICKNESS) } else { 0. }
    }
}

#[derive(IntoElement)]
pub struct SearchTextArea {
    id: SharedString,
    editor: Entity<TextField>,
    frame: Frame,
    style: Style,
    history: AnyElement,
    clear: Option<AnyElement>,
    new_line: AnyElement,
    extras: Vec<AnyElement>,
    background: Option<Hsla>,
    rows: Rows,
    place: Option<Rc<Cell<Bounds<Pixels>>>>,
}

impl SearchTextArea {
    /// A field `id` editing `editor`, in a border with `frame`'s insets, with its history and new
    /// line buttons, each `BUTTON` square.
    pub fn new(
        id: impl Into<SharedString>,
        editor: Entity<TextField>,
        frame: Frame,
        style: Style,
        history: impl IntoElement,
        new_line: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            editor,
            frame,
            style,
            history: history.into_any_element(),
            clear: None,
            new_line: new_line.into_any_element(),
            extras: Vec::new(),
            background: None,
            rows: Rows::default(),
            place: None,
        }
    }

    /// Keeps where the field was last painted in `place`: its history shows under it.
    pub fn place(mut self, place: Rc<Cell<Bounds<Pixels>>>) -> Self {
        self.place = Some(place);
        self
    }

    /// The clear button, shown while the field has text (`ClearAction`).
    pub fn clear(mut self, clear: Option<impl IntoElement>) -> Self {
        self.clear = clear.map(IntoElement::into_any_element);
        self
    }

    /// An extra action after the icons (`setExtraActions`).
    pub fn extra(mut self, button: impl IntoElement) -> Self {
        self.extras.push(button.into_any_element());
        self
    }

    /// The rows shown.
    pub fn rows(mut self, rows: Rows) -> Self {
        self.rows = rows;
        self
    }

    pub fn background(mut self, background: Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// An action button sized as the field's (`MyActionButton`).
    pub fn button(button: ActionButton) -> ActionButton {
        button.size(px(BUTTON)).icon_size(px(16.))
    }

    /// `ClearAction`'s button, which has no background under the mouse (`ActionButtonLook.INPLACE_LOOK`). It clears the field and
    /// leaves the focus where it is.
    pub fn clear_button(id: impl Into<ElementId>, editor: Entity<TextField>) -> ActionButton {
        Self::button(ActionButton::new(id, "expui/general/closeSmall.svg"))
            .hovered_icon("expui/general/closeSmallHovered.svg")
            .hover_background(gpui::transparent_black())
            .pressed_background(gpui::transparent_black())
            .on_click(move |_, _, cx| editor.update(cx, |field, cx| field.set_text("", cx)))
    }

    /// An option's button (`setExtraActions`), such as Match Case, `key` its text in `FindBundle`. Tab reaches it.
    pub fn option_button(
        id: impl Into<ElementId>,
        icon: &'static str,
        key: &str,
        selected: bool,
        focus: &FocusHandle,
        cx: &App,
    ) -> ActionButton {
        // `JBUI.CurrentTheme.SearchOption`.
        let theme = crate::ActiveTheme::theme(cx);
        let background = theme.color_or("SearchOption.selectedBackground", 0x5C6164);
        let hovered = theme.color_or("SearchOption.selectedHoveredBackground", 0x5C6164);
        let pressed = theme.color_or("SearchOption.selectedPressedBackground", 0x5C6164);
        Self::button(ActionButton::new(id, icon))
            .help(option_tooltip(key, None, cx))
            .selected(selected, background, None)
            .selected_states(hovered, pressed)
            .focusable(focus)
    }

    /// The field's height with one row: a button in the icons' insets, in the border.
    pub fn height(frame: Frame, style: Style) -> f32 {
        Self::height_with_rows(frame, style, Rows::default())
    }

    /// The field's height: the higher of the icons and the text pane showing `rows`, in the border.
    pub fn height_with_rows(frame: Frame, style: Style, rows: Rows) -> f32 {
        let (top, bottom) = Self::icons_border(style);
        let pane = SCROLL_TOP
            + rows.insets.0
            + rows.height
            + rows.insets.1
            + SCROLL_BOTTOM
            + if rows.horizontal_bar { f32::from(scrollbar::THICKNESS) } else { 0. };
        frame.top + (top + BUTTON + bottom).max(pane) + frame.bottom
    }

    /// `createHistoryButtonBorder` in the New UI: `empty(1, 3, 1, 8)` with islands, else
    /// `empty(2, 3, 0, 8)`, as (top, left, right).
    fn history_border(style: Style) -> (f32, f32, f32) {
        if style.islands { (1., 3., 8.) } else { (2., 3., 8.) }
    }

    /// `createIconsPanelBorder`: `empty(1, 0)` with islands, else `emptyTop(2)`, as (top,
    /// bottom).
    fn icons_border(style: Style) -> (f32, f32) {
        if style.islands { (1., 1.) } else { (2., 2.) }
    }

    /// The width the icons and extra actions take at the right.
    pub fn icons_width(style: Style, clear: bool, extras: usize) -> f32 {
        let clear = if clear || style.reserve_clear { BUTTON } else { 0. };
        let grid = if extras == 0 { 0. } else { extras as f32 * BUTTON + (extras - 1) as f32 * EXTRA_GAP + EXTRA_RIGHT };
        let new_line = if style.new_line { BUTTON } else { 0. };
        clear + new_line + ICONS_RIGHT + grid
    }

    /// The field's preferred width (`BorderLayout`): the border, the history button's wrapper,
    /// the text pane holding `text` pixels of text, and the icons, 3 between each.
    pub fn preferred_width(frame: Frame, style: Style, text: f32, clear: bool, extras: usize) -> f32 {
        Self::text_x(frame, style) + text + SCROLL_RIGHT + GAP + Self::icons_width(style, clear, extras) + frame.right
    }

    /// The width of the text's viewport in a field `width` wide.
    pub fn viewport_width(frame: Frame, style: Style, width: f32, clear: bool, extras: usize) -> f32 {
        width - Self::preferred_width(frame, style, 0., clear, extras)
    }

    /// The text area's own top inset (its `getBorderInsets` in the new UI).
    pub fn text_area_top_inset(style: Style) -> f32 {
        if style.islands { 1. } else { 3. }
    }

    /// Where the text area is in a field at `field`, down to the field's bottom right.
    pub fn text_area(field: Bounds<Pixels>, frame: Frame, style: Style) -> Bounds<Pixels> {
        let origin = field.origin + gpui::point(px(Self::text_x(frame, style)), px(frame.top + SCROLL_TOP));
        Bounds::from_corners(origin, field.bottom_right())
    }

    /// Where the text starts from the field's left.
    pub fn text_x(frame: Frame, style: Style) -> f32 {
        let (_, left, right) = Self::history_border(style);
        frame.left + left + BUTTON + right + GAP
    }
}

impl RenderOnce for SearchTextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (frame, style) = (self.frame, self.style);
        let focused = self.editor.read(cx).has_focus(window);
        let theme = crate::ActiveTheme::theme(cx);
        // `DarculaUIUtil.COMPONENT_ARC`.
        let arc = theme.int("Component.arc", 8) as f32;
        let focus_color = theme.color_or("Component.focusColor", 0x3871E1);
        // `DarculaUIUtil.getOutlineColor`.
        let outline_color = if focused {
            theme.color_or("Component.focusedBorderColor", 0x87AFDA)
        } else {
            theme.color_or("Component.borderColor", 0x40434A)
        };
        // Light themes fill inside the ring (`JBColor.isBright()`) with
        // `UIUtil.getTextFieldBackground`.
        let inside = (!theme.is_dark()).then(|| theme.color_or("TextField.background", 0xFFFFFF));
        let border_style = style.border;
        let place = self.place;
        let ring = gpui::canvas(
            move |bounds, _, _| {
                if let Some(place) = &place {
                    place.set(bounds);
                }
            },
            move |bounds, _, window, cx| {
                use crate::darcula;
                use crate::java2d::fill_even_odd;
                let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                match border_style {
                    // `FindPopupPanel`'s border: `paintDarculaSearchArea` with a custom focus
                    // border.
                    FieldBorder::SearchArea => {
                        if let Some(inside) = inside {
                            fill_even_odd(&darcula::search_area_inside(x, y, w, h, arc), inside, bounds, window, cx);
                        }
                        if focused {
                            fill_even_odd(&darcula::search_area_focus(x, y, w, h, arc, true), focus_color, bounds, window, cx);
                        }
                        fill_even_odd(&darcula::search_area_outline(x, y, w, h, arc), outline_color, bounds, window, cx);
                    }
                    // `SearchReplaceComponent`'s Islands border: `paintComponentBorder` inside
                    // `SEARCH_FIELD_EMPTY_INSETS`.
                    FieldBorder::Component => {
                        let inset = SEARCH_FIELD_EMPTY_INSETS;
                        let (x, y, w, h) = (x + inset, y + inset, w - 2. * inset, h - 2. * inset);
                        if let Some(inside) = inside {
                            fill_even_odd(&darcula::inside_component_border(x, y, w, h, arc), inside, bounds, window, cx);
                        }
                        let color = if focused { focus_color } else { outline_color };
                        fill_even_odd(&darcula::component_border(x, y, w, h, focused, darcula::BW, arc), color, bounds, window, cx);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let (history_top, history_left, _) = SearchTextArea::history_border(style);
        let text_x = SearchTextArea::text_x(frame, style);
        let icons_width = SearchTextArea::icons_width(style, self.clear.is_some(), self.extras.len());
        let (icons_top, _) = SearchTextArea::icons_border(style);
        let mut extras = div().flex().gap(px(EXTRA_GAP)).pr(px(EXTRA_RIGHT));
        for extra in self.extras {
            extras = extras.child(extra);
        }
        let clear_slot = (self.clear.is_some() || style.reserve_clear).then(|| div().w(px(BUTTON)).h(px(BUTTON)).children(self.clear));
        // The scroll pane: an opaque bar takes its room from the viewport, an overlay one lies over it.
        self.editor.update(cx, |field, _| {
            field.set_insets(gpui::Edges { top: px(self.rows.insets.0), bottom: px(self.rows.insets.1), ..Default::default() })
        });
        let mut pane = div().relative().size_full();
        let mut viewport = div().absolute().top_0().left_0().right_0().bottom_0();
        if let Some([vertical, horizontal]) = self.editor.read(cx).bars() {
            let legacy = scrollbar::style(cx) == scrollbar::Style::Legacy;
            if legacy && self.rows.vertical_bar {
                viewport = viewport.right(scrollbar::THICKNESS);
            }
            if legacy && self.rows.horizontal_bar {
                viewport = viewport.bottom(scrollbar::THICKNESS);
            }
            pane = pane
                .child(viewport.child(self.editor.clone()))
                .when(self.rows.vertical_bar, |pane| {
                    // Above a horizontal bar that takes its room from the text (`JBScrollPane.Layout`).
                    let corner = if legacy && self.rows.horizontal_bar { scrollbar::THICKNESS } else { px(0.) };
                    pane.child(scrollbar::overlay(&vertical, scrollbar::Axis::Vertical, false).bottom(corner))
                })
                .when(self.rows.horizontal_bar, |pane| {
                    pane.child(scrollbar::overlay(&horizontal, scrollbar::Axis::Horizontal, self.rows.vertical_bar))
                });
        } else {
            pane = pane.child(viewport.child(self.editor.clone()));
        }
        div()
            .id(self.id.clone())
            .relative()
            .w_full()
            .h(px(SearchTextArea::height_with_rows(frame, style, self.rows)))
            .when_some(self.background, |d, bg| d.bg(bg))
            .child(ring)
            .child(div().absolute().left(px(frame.left + history_left)).top(px(frame.top + history_top)).child(self.history))
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .right(px(frame.right + icons_width + GAP + SCROLL_RIGHT))
                    .top(px(frame.top + SCROLL_TOP))
                    .bottom(px(frame.bottom + SCROLL_BOTTOM))
                    .child(pane),
            )
            .child(
                div()
                    .absolute()
                    .right(px(frame.right))
                    .top(px(frame.top + icons_top))
                    .flex()
                    .children(clear_slot)
                    .children(style.new_line.then_some(self.new_line))
                    .child(div().w(px(ICONS_RIGHT)))
                    .child(extras),
            )
    }
}

use gpui::prelude::FluentBuilder as _;

/// `SearchTextArea.ShowHistoryAction`: FindBundle's text, with Show Search History's shortcuts.
pub fn history_tooltip(search: bool, cx: &App) -> crate::help_tooltip::HelpTooltip {
    let key = if search { "find.search.history" } else { "find.replace.history" };
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    crate::help_tooltip::HelpTooltip::new(text).shortcut(crate::popup_menu::ActionShortcuts::text("ShowSearchHistory", cx))
}

/// `FindPopupPanel.MySwitchStateToggleAction`: FindBundle's text, its mnemonic as its shortcut
/// (`KeymapUtil.getShortcutsForMnemonicCode`: Alt with the letter, and Control on macOS), and
/// the description `SearchTextArea.setExtraActions` gives the field's buttons. The help for regular expressions, which the regex
/// option links to, shows in the middle of the component that is at `over`, or of the button.
pub fn option_tooltip(key: &str, over: Option<&Rc<Cell<Bounds<Pixels>>>>, cx: &App) -> crate::help_tooltip::HelpTooltip {
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    let mnemonic = text.find('&').and_then(|i| text[i + 1..].chars().next()).map(|c| c.to_ascii_lowercase().to_string());
    let shortcut =
        mnemonic.map(|key| crate::keymap_text::shortcut_text(&[(cfg!(target_os = "macos"), true, false, false, key.as_str())]).into());
    let description = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.embedded.buttons.description", &[], cx);
    let mut tooltip = crate::help_tooltip::HelpTooltip::new(text.replacen('&', "", 1)).shortcut(shortcut);
    if let Some(description) = description {
        tooltip = tooltip.description(description);
    }
    // The regex option links to the expressions' help.
    if key == "find.regex"
        && let Some(link) = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.regex.help.link", &[], cx)
    {
        let over = over.cloned();
        let show = move |button: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            crate::regex_help::show(over.as_ref().map_or(button, |over| over.get()), window, cx)
        };
        tooltip = tooltip.link(link, Some(Rc::new(show)));
    }
    tooltip
}

/// An option's text without its mnemonic, and its shortcut's, as Find in Files' empty text names
/// it (`getOptionText`): the mnemonic's first keystroke.
pub fn option_text(key: &str, cx: &App) -> (String, String) {
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    let mnemonic = text.find('&').and_then(|i| text[i + 1..].chars().next()).map(|c| c.to_ascii_lowercase().to_string());
    let mac = cfg!(target_os = "macos");
    let shortcut = mnemonic.map(|key| crate::keymap_text::shortcut_text(&[(mac, true, false, false, key.as_str())]));
    (text.replacen('&', "", 1), shortcut.unwrap_or_default())
}

/// `SearchTextArea.NewLineAction`: FindBundle's text, and its keystroke, Shift with Command on
/// macOS and Control elsewhere and Enter (`getNewLineKeystroke`).
pub fn new_line_tooltip(cx: &App) -> crate::help_tooltip::HelpTooltip {
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.new.line", &[], cx).unwrap_or_default();
    let mac = cfg!(target_os = "macos");
    let shortcut = crate::keymap_text::shortcut_text(&[(!mac, false, true, mac, "enter")]);
    crate::help_tooltip::HelpTooltip::new(text).shortcut(Some(shortcut.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, KeyUpEvent, Keystroke, Modifiers, MouseButton, Render, TestAppContext, point};

    struct Option {
        pressed: Rc<Cell<usize>>,
        option: FocusHandle,
        elsewhere: FocusHandle,
    }

    impl Render for Option {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let pressed = self.pressed.clone();
            let button = SearchTextArea::option_button("words", "expui/inline/exactWords.svg", "find.whole.words", true, &self.option, cx)
                .on_click(move |_, _, _| pressed.set(pressed.get() + 1));
            div().size_full().child(button).child(div().track_focus(&self.elsewhere))
        }
    }

    #[gpui::test]
    fn space_presses_an_option_that_a_press_does_not_focus(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Light", cx).expect("the theme"));
        let pressed = Rc::new(Cell::new(0));
        let count = pressed.clone();
        let (view, mut cx) = cx.add_window_view(|_, cx| Option { pressed, option: cx.focus_handle(), elsewhere: cx.focus_handle() });
        let cx = &mut cx;
        let (option, elsewhere) = view.read_with(cx, |view, _| (view.option.clone(), view.elsewhere.clone()));
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&elsewhere, cx);
        });
        cx.run_until_parked_with_frame();
        let at = point(px(11.), px(11.));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        assert_eq!(count.get(), 1);
        assert!(cx.update(|window, _| elsewhere.is_focused(window)));
        cx.update(|window, cx| window.focus(&option, cx));
        cx.run_until_parked_with_frame();
        for (keys, expected) in [("space", 2), ("enter", 2), ("shift-space", 2), ("space", 3)] {
            cx.simulate_keystrokes(keys);
            cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(keys).expect("a key") });
            assert_eq!(count.get(), expected, "{keys}");
        }
    }
}
