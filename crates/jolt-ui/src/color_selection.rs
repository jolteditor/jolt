// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ui/tabs/ColorSelectionComponent.java
// - platform/lang-impl/src/com/intellij/ui/tabs/ColorButtonBase.java
// - platform/lang-impl/src/com/intellij/ui/tabs/FileColorManagerImpl.java (the colors and their names)
// - platform/platform-impl/src/com/intellij/notification/impl/ui/StickyButton.java
// - platform/platform-impl/src/com/intellij/notification/impl/ui/StickyButtonUI.java

//! A row of colors with names to choose one from (`ColorSelectionComponent`), and a last button for any other color, which opens the
//! color picker. A color's name shows while it is chosen or under the mouse.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px,
};
use jolt_theme::Color;

use crate::checkbox::RadioGroup;
use crate::color_chooser::Picking;
use crate::color_util::{brighter, channels, gray, shift};
use crate::popup_menu::ActionTexts;
use crate::text_metrics::{centered, integer_string_width, java_string_width};
use crate::{ActiveTheme as _, FontMetrics, Theme, hsla};

const BUNDLE: &str = "messages.IdeBundle";
/// The space between the buttons (`GridLayout(1, 0, 5, 5)`).
const GAP: f32 = 5.;
/// `ColorButtonBase`'s border, above and below its text and beside it.
const BORDER: (f32, f32) = (5., 10.);
/// `ColorButtonUI.getArcSize`.
const ARC: f32 = 15.;
/// `StickyButtonUI.FONT_SIZE` and `BW`.
const FONT_SIZE: f32 = 11.;
const BW: f32 = 1.;
/// The colors' names, their keys in a theme and what they are where it has none, light and dark (`FileColorManagerImpl.ourDefaultColors`).
const FILE_COLORS: [(&str, &str, [u32; 2]); 7] = [
    ("Blue", "color.name.blue", [0xEAF6FF, 0x4F556B]),
    ("Gray", "color.name.gray", [0xF5F5F5, 0x45484A]),
    ("Green", "color.name.green", [0xEFFAE7, 0x49544A]),
    ("Orange", "color.name.orange", [0xF6E9DC, 0x806052]),
    ("Rose", "color.name.rose", [0xF2DCDA, 0x6E535B]),
    ("Violet", "color.name.violet", [0xE6E0F1, 0x534A57]),
    ("Yellow", "color.name.yellow", [0xFFFFE4, 0x4F4B41]),
];

/// A color to choose.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedColor {
    /// What it is kept as.
    pub id: SharedString,
    pub name: SharedString,
    pub color: Color,
}

impl NamedColor {
    /// The colors for files (`FileColorManager`), by their names in English.
    pub fn of_files(cx: &App) -> Vec<Self> {
        let theme = cx.theme();
        let text = |key: &str, otherwise: &str| {
            ActionTexts::message(BUNDLE, key, &[], cx).map_or_else(|| otherwise.to_owned(), |text| text.to_string())
        };
        FILE_COLORS
            .iter()
            .map(|(id, key, [light, dark])| {
                let [r, g, b] = channels(theme.color_or(&format!("FileColor.{id}"), if theme.is_dark() { *dark } else { *light }));
                // `getAlias`.
                let brown = theme.is_dark() && *id == "Yellow";
                let name = if brown { text("color.name.brown", "Brown") } else { text(key, id) };
                Self { id: (*id).into(), name: name.into(), color: Color::rgb(r, g, b) }
            })
            .collect()
    }
}

/// The user chose a color, or another one with the picker.
pub struct ColorSelected;

pub struct ColorSelection {
    colors: Vec<NamedColor>,
    /// The chosen one's place, where the button for others comes last.
    selected: Option<usize>,
    /// What was picked with that button.
    custom: Option<Color>,
    focus: Vec<FocusHandle>,
    hovered: Option<usize>,
    /// Where the last button is, for the picker to point at.
    place: Rc<Cell<Bounds<Pixels>>>,
    picking: Picking,
}

impl EventEmitter<ColorSelected> for ColorSelection {}

impl ColorSelection {
    pub fn new(colors: Vec<NamedColor>, cx: &mut Context<Self>) -> Self {
        let focus = (0..=colors.len()).map(|_| cx.focus_handle().tab_stop(true)).collect();
        Self { colors, selected: None, custom: None, focus, hovered: None, place: Rc::default(), picking: Picking::default() }
    }

    /// Chooses the color with this id, if there is one (`setSelectedColor`).
    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.colors.iter().position(|color| color.id == id) {
            self.selected = Some(index);
            cx.notify();
        }
    }

    /// Chooses a color of its own (`setCustomButtonColor`).
    pub fn select_custom(&mut self, color: Color, cx: &mut Context<Self>) {
        self.custom = Some(color);
        self.selected = Some(self.colors.len());
        cx.notify();
    }

    /// The chosen color's id, or its digits if it has none (`getSelectedColorName`). One picked that is among the colors has its id.
    pub fn selected(&self) -> Option<SharedString> {
        let index = self.selected?;
        if let Some(color) = self.colors.get(index) {
            return Some(color.id.clone());
        }
        let custom = self.custom.unwrap_or(Color::WHITE);
        let known = self.colors.iter().find(|color| color.color == custom);
        Some(known.map_or_else(|| custom.to_hex(false).to_lowercase().into(), |color| color.id.clone()))
    }

    fn press(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(index);
        cx.emit(ColorSelected);
        cx.notify();
        if index < self.colors.len() {
            return;
        }
        // `CustomColorButton.doPerformAction`: under its middle.
        let place = self.place.get();
        let middle = (f32::from(place.size.width) as i32 / 2) as f32;
        let at = point(place.origin.x + px(middle), place.bottom());
        let picked = |this: &mut Self, color, cx: &mut Context<Self>| {
            this.select_custom(color, cx);
            cx.emit(ColorSelected);
        };
        self.picking = Picking::open(self.custom, false, at, self.focus[index].clone(), |this| &mut this.picking, picked, window, cx);
    }

    fn label(&self, index: usize, cx: &App) -> SharedString {
        self.colors.get(index).map_or_else(
            || ActionTexts::message(BUNDLE, "settings.file.color.custom.name", &[], cx).unwrap_or_else(|| "Custom".into()),
            |color| color.name.clone(),
        )
    }

    /// The colors of a button: its own, its text's and its border's (`ColorButtonUI`, `getForeground`).
    fn look(&self, index: usize, focused: bool, theme: &Theme) -> (Hsla, Hsla, Option<Hsla>) {
        let (selected, custom) = (self.selected == Some(index), index == self.colors.len());
        let foreground = theme.color_or("Label.foreground", if theme.is_dark() { 0xBBBBBB } else { 0 });
        let color = match self.colors.get(index) {
            Some(color) => hsla(color.color),
            None => self.custom.map_or_else(|| white(theme), hsla),
        };
        let text = match (selected, custom) {
            (true, true) if !theme.is_dark() => gpui::black(),
            (true, _) => foreground,
            (false, true) => gray(),
            (false, false) if self.hovered == Some(index) => gray(),
            (false, false) => color,
        };
        let border = match (focused, theme.is_dark()) {
            (true, true) => Some(brighter(color)),
            (true, false) => Some(shift(color, 0.7)),
            (false, dark) => (custom && dark).then(gray),
        };
        (color, text, border)
    }
}

/// `JBColor.WHITE`.
fn white(theme: &Theme) -> Hsla {
    if theme.is_dark() { theme.color_or("List.background", 0x191A1C) } else { gpui::white() }
}

impl Render for ColorSelection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
        let metrics = FontMetrics::new(&theme.ui_font_family, px(FONT_SIZE), FontWeight::BOLD, cx);
        let labels: Vec<_> = (0..=self.colors.len()).map(|index| self.label(index, cx)).collect();
        let widths: Vec<_> = labels.iter().map(|label| f32::from(java_string_width(label, &font, px(FONT_SIZE), window))).collect();
        // All as wide as the widest (`GridLayout`).
        let width = widths.iter().copied().fold(0., f32::max) + 2. * BORDER.1;
        let height = metrics.height as f32 + 2. * BORDER.0;
        // Their texts are placed by the metrics of the graphics they're drawn on, whose advances are whole
        // (`BasicToggleButtonUI.paint`).
        let widths = labels.iter().map(|label| f32::from(integer_string_width(label, &font, px(FONT_SIZE), window))).collect::<Vec<_>>();
        let active = window.is_window_active();
        let group = if self.selected.is_none() { RadioGroup::none_selected() } else { RadioGroup::default() };
        let this = cx.weak_entity();
        let buttons = labels.into_iter().zip(widths).enumerate().map(|(index, (label, text_width))| {
            let focus = self.focus[index].clone().tab_stop(group.is_tab_stop(self.selected == Some(index)));
            let (color, text, border) = self.look(index, focus.is_focused(window) && active, cx.theme());
            let left = BORDER.1 + centered(width - 2. * BORDER.1, text_width);
            let baseline = metrics.label_baseline(BORDER.0 as i32, metrics.height);
            let shape = canvas(|_, _, _| {}, move |bounds, _, window, cx| paint(bounds, color, border, window, cx));
            let place = (index == self.colors.len()).then(|| {
                let place = self.place.clone();
                canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().size_full()
            });
            let button = div()
                .id(("color", index))
                .relative()
                .flex_none()
                .w(px(width))
                .h(px(height))
                .child(shape.absolute().size_full())
                .children(place)
                .child(crate::form::text_at(label, left, baseline, px(FONT_SIZE), text, cx).font_weight(FontWeight::BOLD))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.hovered = Some(index);
                    } else if this.hovered == Some(index) {
                        this.hovered = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.press(index, window, cx)));
            // The arrow keys only choose: the last button's picker stays closed.
            let this = this.clone();
            let chosen = move |_, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.selected = Some(index);
                    cx.emit(ColorSelected);
                    cx.notify();
                })
                .ok();
            };
            let button = group.add(button, focus.clone(), Rc::new(chosen));
            crate::button::with_focus(button, focus, None)
        });
        div().flex().flex_none().gap(px(GAP)).children(buttons.collect::<Vec<_>>()).children(self.picking.element())
    }
}

/// `StickyButtonUI.paint`.
fn paint(bounds: Bounds<Pixels>, color: Hsla, border: Option<Hsla>, window: &mut Window, cx: &mut App) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let outer = crate::java2d::round_rectangle(x, y, width, height, ARC, ARC);
    crate::java2d::fill_even_odd(&outer, color, bounds, window, cx);
    if let Some(border) = border {
        let inner = crate::java2d::round_rectangle(x + BW, y + BW, width - 2. * BW, height - 2. * BW, ARC - BW, ARC - BW);
        crate::java2d::fill_even_odd(&[outer, inner].concat(), border, bounds, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn arrows_choose_neighbours_and_custom_opens_the_picker(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (colors, mut cx) = cx.add_window_view(|_, cx| ColorSelection::new(NamedColor::of_files(cx), cx));
        let cx = &mut cx;
        cx.update(|window, cx| {
            window.activate_window();
            colors.update(cx, |colors, cx| colors.select("Gray", cx));
            window.focus(&colors.read(cx).focus[1].clone(), cx);
        });
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("right");
        assert_eq!(cx.update(|_, cx| colors.read(cx).selected()).as_deref(), Some("Green"));
        cx.simulate_keystrokes("left left");
        assert_eq!(cx.update(|_, cx| colors.read(cx).selected()).as_deref(), Some("Blue"));
        // The last one, without its picker.
        cx.update(|window, cx| {
            colors.update(cx, |colors, cx| {
                let last = colors.colors.len() - 1;
                colors.select(&colors.colors[last].id.clone(), cx);
                window.focus(&colors.focus[last].clone(), cx);
            })
        });
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("right");
        cx.run_until_parked_with_frame();
        assert!(cx.update(|_, cx| colors.read(cx).picking.element()).is_none());
        cx.simulate_keystrokes("space");
        cx.run_until_parked_with_frame();
        assert!(cx.update(|_, cx| colors.read(cx).picking.element()).is_some());
    }
}
