// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/BookmarkTypeChooser.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ChooseBookmarkTypeAction.kt (the popup)
// - platform/platform-api/src/com/intellij/ui/components/panels/RowGridLayout.kt

//! The popup that gives a bookmark a mnemonic, a digit or a letter, and a description with it. A key or a double click takes
//! one at once; a click selects it, for Enter to take it with the description.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement, Render, SharedString, Size, Styled, Window, div, px,
};
use jolt_ui::button::Button;
use jolt_ui::form::{BorderedField, FIELD_INSETS, field_height};
use jolt_ui::form_layout::{Cell, comment_list};
use jolt_ui::popup_window::{allowed_bounds, best_place, border_inset, default_content_border, shown_at};
use jolt_ui::text_field::TextField;
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::{ActiveTheme, FontMetrics};

use super::manager::BUNDLE;
use super::model::BookmarkType;
use crate::main_menu::message;

/// The panel's border: at its sides and its bottom.
const SIDE: f32 = 20.;
const BOTTOM: f32 = 14.;
/// The room above the comment, and the gaps between the rows (`MySpacingConfiguration`).
const COMMENT_TOP: f32 = 2.;
const MEDIUM_GAP: f32 = 16.;
const SMALL_GAP: f32 = 8.;
/// The grids of buttons: their cells, their rows, the gap between cells and the one after the digits (`SHARED_LAYOUT`).
const CELL: Size<f32> = Size { width: 30., height: 34. };
const ROWS: usize = 4;
const GAP: f32 = 2.;
const DIGITS_RIGHT: f32 = 14.;
/// A legend's dot, with the gap after it (`JLabel.getIconTextGap`), and the gap between two cells of a row.
const DOT: f32 = 8.;
const ICON_TEXT_GAP: f32 = 4.;
const CELLS_GAP: f32 = 16.;

/// A grid's columns (`RowGridLayout.getGridSize`).
fn columns(count: usize) -> usize {
    count.div_ceil(ROWS)
}

/// Where a button is in its grid (`RowGridLayout.layoutContainer`): the last row is centered.
fn place(index: usize, count: usize) -> (f32, f32) {
    let columns = columns(count);
    let (row, column) = (index / columns, index % columns);
    let missing = ((row + 1) * columns).saturating_sub(count) as f32;
    let x = (missing * (CELL.width + GAP) / 2.).floor() + column as f32 * (CELL.width + GAP);
    (x, row as f32 * (CELL.height + GAP))
}

/// The buttons' signs and places, and the size they take together.
fn grid() -> (Vec<(BookmarkType, Bounds<f32>)>, Size<f32>) {
    let (digits, letters): (Vec<_>, Vec<_>) =
        BookmarkType::all_signs().partition(|kind| kind.mnemonic().is_some_and(|sign| sign.is_ascii_digit()));
    let width = |count: usize| columns(count) as f32 * (CELL.width + GAP) - GAP;
    let letters_left = width(digits.len()) + DIGITS_RIGHT;
    let size = gpui::size(letters_left + width(letters.len()), ROWS as f32 * (CELL.height + GAP) - GAP);
    let mut buttons = Vec::new();
    for (kinds, left) in [(digits, 0.), (letters, letters_left)] {
        for (index, kind) in kinds.iter().enumerate() {
            let (x, y) = place(index, kinds.len());
            buttons.push((*kind, Bounds::new(gpui::point(left + x, y), CELL)));
        }
    }
    (buttons, size)
}

/// `BookmarkLayoutGrid.next`: the button that an arrow key goes to from `from`, from the other side past the last one.
fn next(buttons: &[(BookmarkType, Bounds<f32>)], size: Size<f32>, from: usize, (dx, dy): (f32, f32)) -> Option<usize> {
    let source = buttons[from].1;
    let offset = |delta: f32, size: f32| match delta {
        delta if delta < 0. => delta,
        delta if delta > 0. => delta + size,
        _ => (size / 2.).floor(),
    };
    let start = source.origin + gpui::point(offset(dx, CELL.width), offset(dy, CELL.height));
    let search = |mut at: gpui::Point<f32>| {
        while (0. ..size.width).contains(&at.x) && (0. ..size.height).contains(&at.y) {
            let is_at =
                |bounds: &Bounds<f32>| (bounds.left()..bounds.right()).contains(&at.x) && (bounds.top()..bounds.bottom()).contains(&at.y);
            if let Some(index) = buttons.iter().position(|(_, bounds)| is_at(bounds)) {
                return Some(index);
            }
            at += gpui::point(dx * (CELL.width / 2.).floor(), dy * (CELL.height / 2.).floor());
        }
        None
    };
    search(start).or_else(|| {
        let wrapped = |delta: f32, at: f32, size: f32| match delta {
            delta if delta > 0. => 0.,
            delta if delta < 0. => delta + size,
            _ => at,
        };
        search(gpui::point(wrapped(dx, start.x, size.width), wrapped(dy, start.y, size.height)))
    })
}

pub(super) enum ChooserEvent {
    /// `onChosen`: the sign with the description.
    Chosen(BookmarkType, String),
    Dismissed,
}

pub(super) struct TypeChooser {
    title: SharedString,
    current: Option<BookmarkType>,
    assigned: Vec<BookmarkType>,
    buttons: Vec<FocusHandle>,
    field: Entity<TextField>,
}

impl EventEmitter<ChooserEvent> for TypeChooser {}

impl Focusable for TypeChooser {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.buttons[0].clone()
    }
}

/// A dot in `color` and what it stands for (`createLegend`): the element with its size.
fn legend(color: gpui::Hsla, text: String, window: &Window, cx: &App) -> (gpui::Div, f32, f32) {
    let label = Cell::label(text, window, cx);
    let (width, height) = (DOT + ICON_TEXT_GAP + label.width, label.height);
    let dot = div().absolute().left_0().top(px(((height - DOT) / 2.).floor())).size(px(DOT)).rounded_full().bg(color);
    let text = div().absolute().top_0().left(px(DOT + ICON_TEXT_GAP)).child(label.element);
    (div().absolute().w(px(width)).h(px(height)).child(dot).child(text), width, height)
}

impl TypeChooser {
    /// Opens the popup at `at` in `parent`, or with its bottom at `above` where it doesn't fit below: `current` is the
    /// bookmark's sign, `assigned` are those taken.
    pub fn open(
        title: String,
        current: Option<BookmarkType>,
        assigned: Vec<BookmarkType>,
        description: &str,
        place: crate::file_path_popup::PopupPlace,
        parent: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let hint = message(BUNDLE, "mnemonic.chooser.description", &[], cx);
        let chooser = cx.new(|cx| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(description, cx);
                field.set_empty_text(hint);
                field
            });
            let buttons = grid().0.iter().map(|_| cx.focus_handle()).collect();
            Self { title: title.into(), current, assigned, buttons, field }
        });
        let border = default_content_border(cx);
        let size = chooser.read(cx).size(parent, cx).map(|side| side + 2. * border_inset(border));
        let (frame, screen) = (parent.bounds().origin, allowed_bounds(parent, cx));
        let mut origin = frame + place.position;
        if let Some(line_top) = place.above {
            origin = best_place(origin, frame.y + px(line_top), size, TitlePanel::height(cx), screen, cx);
        }
        let mut bounds = Bounds::new(shown_at(origin, border), size.map(px));
        if let Some(screen) = screen {
            jolt_ui::help_tooltip::move_to_fit(&mut bounds, screen);
        }
        let shown = jolt_ui::component_popup::ComponentPopup {
            bounds,
            stays_when_inactive: false,
            dismissed: || ChooserEvent::Dismissed,
            closes: |_| true,
        };
        jolt_ui::component_popup::show(chooser.clone(), shown, parent, cx);
        chooser
    }

    fn size(&self, window: &Window, cx: &App) -> Size<f32> {
        let grid = grid().1;
        let (_, list_width, list_height) = comment_list(&message(BUNDLE, "mnemonic.chooser.comment", &[], cx), window, cx);
        let title = TitlePanel::new(self.title.clone(), true).preferred_width(window, cx);
        let label = FontMetrics::new(&cx.theme().ui_font_family, cx.theme().ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let field = field_height(cx) - 2. * FIELD_INSETS;
        let rows = [TitlePanel::height(cx), COMMENT_TOP + list_height, MEDIUM_GAP, grid.height, MEDIUM_GAP, field, SMALL_GAP, label];
        gpui::size((list_width.max(grid.width) + 2. * SIDE).max(title), rows.iter().sum::<f32>() + BOTTOM)
    }

    /// Selects a sign; the selected one is taken with the description.
    fn choose(&mut self, kind: BookmarkType, cx: &mut Context<Self>) {
        if self.current == Some(kind) {
            return self.save(cx);
        }
        self.current = Some(kind);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(kind) = self.current {
            cx.emit(ChooserEvent::Chosen(kind, self.field.read(cx).text().to_owned()));
        }
    }

    fn key_pressed(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let sign_of = |key: &str| match key.chars().next().filter(|_| key.len() == 1) {
            Some(sign) => Some(BookmarkType::get(sign.to_ascii_uppercase())).filter(|kind| *kind != BookmarkType::DEFAULT),
            None => None,
        };
        let button = self.buttons.iter().position(|button| button.is_focused(window));
        match (key, button) {
            // `AbstractPopup`'s cancel key.
            ("escape", _) if !modifiers.modified() => cx.emit(ChooserEvent::Dismissed),
            // Only the first button and the field are in the traversal order (`LayoutFocusTraversalPolicy.accept`).
            ("tab", _) if !(modifiers.control || modifiers.alt || modifiers.platform) => match button {
                Some(_) => TextField::focus(&self.field, window, cx),
                None => window.focus(&self.buttons[0], cx),
            },
            ("enter", None) if !modifiers.modified() => self.save(cx),
            ("enter", Some(button)) if !modifiers.modified() => {
                self.current = Some(grid().0[button].0);
                self.save(cx);
            }
            ("up" | "down" | "left" | "right", Some(button)) if !modifiers.modified() => {
                let delta = match key {
                    "up" => (0., -1.),
                    "down" => (0., 1.),
                    "left" => (-1., 0.),
                    _ => (1., 0.),
                };
                let (buttons, size) = grid();
                if let Some(next) = next(&buttons, size, button, delta) {
                    window.focus(&self.buttons[next], cx);
                    cx.notify();
                }
            }
            (key, Some(_)) if !modifiers.modified() && sign_of(key).is_some() => {
                self.current = sign_of(key);
                self.save(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `updateButtons`: a button's background, border and text.
    fn colors(&self, kind: BookmarkType, cx: &App) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
        let theme = cx.theme();
        let color = |key: &str, light: u32, dark: u32| theme.color_or(key, if theme.is_dark() { dark } else { light });
        if self.current == Some(kind) {
            let background = color("Bookmark.MnemonicCurrent.background", 0x389FD6, 0x345F85);
            (background, background, color("Bookmark.MnemonicCurrent.foreground", 0xFFFFFF, 0xFEFEFE))
        } else if self.assigned.contains(&kind) {
            let background = color("Bookmark.MnemonicAssigned.background", 0xF7C777, 0x665632);
            (background, background, color("Bookmark.MnemonicAssigned.foreground", 0x000000, 0xBBBBBB))
        } else {
            // What the theme doesn't have is the button's own.
            let border = theme.color_chain(&["Bookmark.MnemonicAvailable.borderColor", "Button.startBorderColor"], 0x40434A);
            (background(cx), border, theme.color_chain(&["Bookmark.MnemonicAvailable.foreground", "Button.foreground"], 0xD1D3D9))
        }
    }
}

/// `JBUI.CurrentTheme.Popup.BACKGROUND`.
fn background(cx: &App) -> gpui::Hsla {
    cx.theme().color_chain(&["Popup.background", "List.background"], 0x26282C)
}

impl Render for TypeChooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size(window, cx);
        let (buttons, grid) = grid();
        let title = TitlePanel::new(self.title.clone(), true).active(window.is_window_active()).render(size.width, window, cx);
        let (list, _, list_height) = comment_list(&message(BUNDLE, "mnemonic.chooser.comment", &[], cx), window, cx);
        let content = size.width - 2. * SIDE;
        let grid_top = COMMENT_TOP + list_height + MEDIUM_GAP;
        let grid_left = SIDE + ((content - grid.width) / 2.).floor();
        let field_top = grid_top + grid.height + MEDIUM_GAP;
        let legend_top = field_top + field_height(cx) - 2. * FIELD_INSETS + SMALL_GAP;
        let mut panel = div()
            .relative()
            .flex_1()
            .child(div().absolute().left(px(SIDE)).top(px(COMMENT_TOP)).w(px(content)).h(px(list_height)).child(list));
        for (index, (kind, bounds)) in buttons.into_iter().enumerate() {
            let (background, border, foreground) = self.colors(kind, cx);
            let button = Button::new(("mnemonic", index), kind.mnemonic().unwrap_or(' ').to_string())
                .small()
                .fixed_width(bounds.size.width)
                .laid_out_height(bounds.size.height)
                .colors(background, border, foreground)
                .focus_handle(self.buttons[index].clone())
                .on_click(cx.listener(move |this, _, _, cx| this.choose(kind, cx)));
            let place = div().absolute().left(px(grid_left + bounds.left())).top(px(grid_top + bounds.top()));
            panel = panel.child(place.cursor_pointer().child(button));
        }
        let field = BorderedField::new(self.field.clone(), content + 2. * FIELD_INSETS);
        panel = panel.child(div().absolute().left(px(SIDE - FIELD_INSETS)).top(px(field_top - FIELD_INSETS)).child(field));
        let dark = cx.theme().is_dark();
        let mut left = SIDE;
        for (color, light, darker, key) in [
            ("Bookmark.MnemonicAssigned.background", 0xF7C777, 0x665632, "mnemonic.chooser.legend.assigned.bookmark"),
            ("Bookmark.MnemonicCurrent.background", 0x389FD6, 0x345F85, "mnemonic.chooser.legend.current.bookmark"),
        ] {
            let color = cx.theme().color_or(color, if dark { darker } else { light });
            let (label, width, _) = legend(color, message(BUNDLE, key, &[], cx), window, cx);
            panel = panel.child(label.left(px(left)).top(px(legend_top)));
            left += width + CELLS_GAP;
        }
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background(cx))
            .font(jolt_ui::fonts::ui_font(&cx.theme().ui_font_family))
            .text_size(cx.theme().ui_font_size)
            .capture_key_down(cx.listener(Self::key_pressed))
            .child(title)
            .child(panel);
        jolt_ui::popup_window::bordered(default_content_border(cx), content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_stand_in_two_grids() {
        let (buttons, size) = grid();
        assert_eq!((size.width, size.height), (330., 142.));
        let at = |sign: char| buttons.iter().find(|(kind, _)| kind.mnemonic() == Some(sign)).map(|(_, b)| (b.left(), b.top())).unwrap();
        assert_eq!([at('1'), at('3'), at('4'), at('0')], [(0., 0.), (64., 0.), (0., 36.), (32., 108.)]);
        assert_eq!([at('A'), at('G'), at('V'), at('Z')], [(108., 0.), (300., 0.), (140., 108.), (268., 108.)]);
    }

    #[test]
    fn arrows_go_around() {
        let (buttons, size) = grid();
        let go = |sign: char, delta| {
            let from = buttons.iter().position(|(kind, _)| kind.mnemonic() == Some(sign)).unwrap();
            next(&buttons, size, from, delta).and_then(|index| buttons[index].0.mnemonic()).unwrap_or(' ')
        };
        assert_eq!([go('1', (1., 0.)), go('3', (1., 0.)), go('G', (1., 0.)), go('1', (-1., 0.))], ['2', 'A', '1', 'G']);
        assert_eq!([go('1', (0., 1.)), go('8', (0., 1.)), go('0', (0., 1.)), go('0', (1., 0.))], ['4', '0', '2', 'V']);
    }
}
