// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/SearchTextArea.java.

//! A search field laid out as `SearchTextArea` lays one out on a single line: in its border, the
//! history button at the left (`createHistoryButtonBorder`), the text 3 pixels on
//! (`BorderLayout(3, 0)`), then the icons panel, which keeps room for the clear button and the new
//! line button whether or not the clear button shows (`updateIconsLayout`), and the extra actions
//! in a grid (`setExtraActions`).

use crate::action_button::ActionButton;
use crate::text_field::TextField;
use gpui::{App, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px};

/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`: the field's buttons (`MyActionButton`).
const BUTTON: f32 = 22.;
/// `createHistoryButtonBorder` in the New UI without islands: `empty(2, 3, 0, 8)`.
const HISTORY_BORDER: (f32, f32, f32) = (2., 3., 8.);
/// `BorderLayout(JBUIScale.scale(3), 0)`.
const GAP: f32 = 3.;
/// `createIconsPanelBorder` without islands: `emptyTop(2)`.
const ICONS_TOP: f32 = 2.;
/// The icons panel's `emptyRight(8)` in the New UI.
const ICONS_RIGHT: f32 = 8.;
/// The extra actions' grid: `GridLayout(1, n, 4, 0)` in `emptyRight(2)`.
const EXTRA_GAP: f32 = 4.;
const EXTRA_RIGHT: f32 = 2.;
/// The text's line: the scroll pane's top inset (2) and the text area's (3) below the border,
/// a text area's line high.
const TEXT_TOP: f32 = 2. + 3.;
const TEXT_HEIGHT: f32 = 18.;

/// The field's frame: its border's insets (`getBorderInsets`), and the box the border paints.
#[derive(Clone, Copy)]
pub struct Frame {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

#[derive(IntoElement)]
pub struct SearchTextArea {
    id: SharedString,
    editor: Entity<TextField>,
    frame: Frame,
    history: ActionButton,
    new_line: ActionButton,
    extras: Vec<ActionButton>,
    background: Option<Hsla>,
}

impl SearchTextArea {
    /// A field `id` editing `editor`, in a border with `frame`'s insets, with its history and new
    /// line buttons.
    pub fn new(
        id: impl Into<SharedString>,
        editor: Entity<TextField>,
        frame: Frame,
        history: ActionButton,
        new_line: ActionButton,
    ) -> Self {
        Self { id: id.into(), editor, frame, history, new_line, extras: Vec::new(), background: None }
    }

    /// The extra actions after the icons (`setExtraActions`).
    pub fn extra(mut self, button: ActionButton) -> Self {
        self.extras.push(button);
        self
    }

    pub fn background(mut self, background: Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// The field's height: the text's row (a 22 pixel text area in its pane's insets, or a
    /// button and the icons' top inset) in the border.
    pub fn height(frame: Frame) -> f32 {
        frame.top + (2. + BUTTON + 2.) + frame.bottom
    }

    /// The width the icons and extra actions take at the right.
    fn icons_width(extras: usize) -> f32 {
        let icons = BUTTON + BUTTON + ICONS_RIGHT;
        let grid = if extras == 0 { 0. } else { extras as f32 * BUTTON + (extras - 1) as f32 * EXTRA_GAP + EXTRA_RIGHT };
        icons + grid
    }
}

impl RenderOnce for SearchTextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame = self.frame;
        let text_empty = self.editor.read(cx).text().is_empty();
        let focused = self.editor.read(cx).is_focused(window);
        let theme = crate::ActiveTheme::theme(cx);
        // `DarculaTextBorder.paintDarculaSearchArea`: inside the component less a pixel all round;
        // focused, the focus ring there, `BW` (2) wide (`DarculaNewUIUtil.paintComponentBorder`);
        // then the outline `BW` further in, a pixel wide (`getOutlineColor`:
        // `Component.focusedBorderColor` or `Component.borderColor`).
        let radius = theme.int("Component.arc", 8) as f32 / 2.;
        let outline_color = if focused {
            theme.color_or("Component.focusedBorderColor", 0x87AFDA)
        } else {
            theme.color_or("Component.borderColor", 0x40434A)
        };
        // The outline's outer corners keep the full arc (`RoundRectangle2D` with `arc`).
        let outline = div().absolute().inset(px(3.)).rounded(px(radius)).border_1().border_color(outline_color);
        let focus_ring = focused.then(|| {
            div().absolute().inset(px(1.)).rounded(px(radius)).border_2().border_color(theme.color_or("Component.focusColor", 0x3871E1))
        });
        let history_x = frame.left + HISTORY_BORDER.1;
        let text_x = frame.left + HISTORY_BORDER.1 + BUTTON + HISTORY_BORDER.2 + GAP;
        let icons_width = Self::icons_width(self.extras.len());
        let button = |b: ActionButton| b.size(px(BUTTON)).icon_size(px(16.));
        let clear_editor = self.editor.clone();
        // `ClearAction`: while there is text, it clears it and keeps the focus in the field.
        let clear = (!text_empty).then(|| {
            button(ActionButton::new(SharedString::from(format!("{}-clear", self.id)), "expui/general/closeSmall.svg")).on_click(
                move |_, window, cx| {
                    clear_editor.update(cx, |field, cx| field.set_text("", cx));
                    TextField::focus(&clear_editor, window, cx);
                },
            )
        });
        let mut extras = div().flex().gap(px(EXTRA_GAP)).pr(px(EXTRA_RIGHT));
        for extra in self.extras {
            extras = extras.child(button(extra));
        }
        div()
            .id(self.id.clone())
            .relative()
            .w_full()
            .h(px(Self::height(frame)))
            .when_some(self.background, |d, bg| d.bg(bg))
            .children(focus_ring)
            .child(outline)
            .child(div().absolute().left(px(history_x)).top(px(frame.top + HISTORY_BORDER.0)).child(button(self.history)))
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .right(px(frame.right + icons_width + GAP))
                    .top(px(frame.top + TEXT_TOP))
                    .h(px(TEXT_HEIGHT))
                    .child(self.editor.clone()),
            )
            .child(
                div()
                    .absolute()
                    .right(px(frame.right))
                    .top(px(frame.top + ICONS_TOP))
                    .flex()
                    .child(div().w(px(BUTTON)).h(px(BUTTON)).children(clear))
                    .child(button(self.new_line))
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
/// (`KeymapUtil.getShortcutsForMnemonicCode`: Control and Option with the letter on macOS), and
/// the description `SearchTextArea.setExtraActions` gives the field's buttons.
pub fn option_tooltip(key: &str, cx: &App) -> crate::help_tooltip::HelpTooltip {
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    let mnemonic = text.find('&').and_then(|i| text[i + 1..].chars().next()).map(|c| c.to_ascii_lowercase().to_string());
    let shortcut = mnemonic.map(|key| crate::popup_menu::mac_shortcut_text(&[(true, true, false, false, key.as_str())]).into());
    let description = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.embedded.buttons.description", &[], cx);
    let mut tooltip = crate::help_tooltip::HelpTooltip::new(text.replacen('&', "", 1)).shortcut(shortcut);
    if let Some(description) = description {
        tooltip = tooltip.description(description);
    }
    // The regex option links to the expressions' help (`RegExHelpPopup`, not ported).
    if key == "find.regex"
        && let Some(link) = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.regex.help.link", &[], cx)
    {
        tooltip = tooltip.link(link, None);
    }
    tooltip
}

/// `SearchTextArea.NewLineAction`: FindBundle's text, and its keystroke, Shift with Command on
/// macOS and Control elsewhere and Enter (`getNewLineKeystroke`).
pub fn new_line_tooltip(cx: &App) -> crate::help_tooltip::HelpTooltip {
    let text = crate::popup_menu::ActionTexts::message("messages.FindBundle", "find.new.line", &[], cx).unwrap_or_default();
    let mac = cfg!(target_os = "macos");
    let shortcut = crate::popup_menu::mac_shortcut_text(&[(!mac, false, true, mac, "enter")]);
    crate::help_tooltip::HelpTooltip::new(text).shortcut(Some(shortcut.into()))
}
