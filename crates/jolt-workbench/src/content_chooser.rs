// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ContentChooser.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/PasteFromHistoryAction.java

//! A dialog to choose from texts, listed by their beginnings, the chosen ones shown below in an editor
//! (`ContentChooser`), and Paste from History, which offers the last texts copied.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, size,
};
use jolt_editor::Editor;
use jolt_settings::AppProperties;
use jolt_ui::action_toolbar;
use jolt_ui::clipboard;
use jolt_ui::colored_text::{CellFont, ColoredCell, Fragment};
use jolt_ui::dialog::{ButtonOrder, DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::jb_list::{JbList, ListRow, ListSelectionChanged, RowDoubleClicked, list_selection_foreground};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts};
use jolt_ui::splitter::Splitter;
use jolt_ui::toolbar_decorator::{ButtonKeys, DecoratorButton, ToolbarDecorator};
use jolt_ui::{ActiveTheme as _, PerformAction};

/// `RETURN_SYMBOL`.
pub(crate) const RETURN_SYMBOL: &str = "\u{23ce}";
/// `mySplitter.setPreferredSize`, and its proportion.
const SIZE: gpui::Size<f32> = size(500., 500.);
const PROPORTION: f32 = 0.3;
/// The scroll pane's minimum size (`JBScrollPane` in its border), and the toolbar's line.
const SCROLL_PANE_MINIMUM: f32 = 20.;
const TOOLBAR_LINE: f32 = 1.;
/// `myUpdateAlarm`'s delay.
const UPDATE_DELAY: Duration = Duration::from_millis(100);
/// `UIUtil.getListCellHPadding`: a `ColoredListCellRenderer`'s ipad.
const CELL_PADDING: f32 = 7.;

/// The key of the Paste from History dialog's place, and of its divider's.
const PASTE_KEY: &str = "com.intellij.openapi.editor.actions.PasteFromHistoryAction$ClipboardContentChooser";

/// `StringUtil.first`, in Java's characters; and whether it cut the text off.
fn first(text: &str, max: usize, append_ellipsis: bool) -> (String, bool) {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > max
    });
    match end {
        Some((end, _)) => (format!("{}{}", &text[..end], if append_ellipsis { "..." } else { "" }), true),
        None => (text.to_owned(), false),
    }
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `StringUtil.convertLineSeparators` with other ones than line feeds.
fn convert_line_separators(text: &str, separator: &str) -> String {
    jolt_editor::document::convert_line_separators(text).replace('\n', separator)
}

/// A text in the list (`ContentChooser.Item`).
struct Item {
    long: SharedString,
    /// Its beginning, and whether that isn't all of it.
    short: RefCell<(String, bool)>,
}

impl Item {
    fn new(long: SharedString) -> Self {
        Self { long, short: RefCell::default() }
    }

    /// `getShortText`.
    fn short_text(&self, max: usize) -> String {
        let mut short = self.short.borrow_mut();
        let length = length(&short.0);
        if length > 0 && !short.1 || length >= max && length > 0 && (length - max) * 10 / length == 0 {
            return short.0.clone();
        }
        *short = if length > max {
            (first(&short.0, max, true).0, true)
        } else {
            let (start, _) = first(&self.long, max * 2 + 1, false);
            if start.find('\r').is_some_and(|at| at > 0) {
                let is_cut = start.len() < self.long.len();
                let (short, is_cut_again) = first(&convert_line_separators(&start, RETURN_SYMBOL), max, true);
                (short, is_cut || is_cut_again)
            } else {
                let (start, is_cut) = first(&self.long, max, true);
                (convert_line_separators(&start, RETURN_SYMBOL), is_cut)
            }
        };
        short.0.clone()
    }
}

type Items = Rc<RefCell<Vec<Rc<Item>>>>;

pub(crate) struct ContentChooser {
    items: Items,
    /// `removeContentAt`.
    remove: Rc<dyn Fn(usize, &mut App)>,
    list: Entity<JbList>,
    viewer: Entity<Editor>,
    /// `renderer.previewChars`: how many characters of a text the list shows.
    preview_chars: Rc<Cell<usize>>,
    update: Option<gpui::Task<()>>,
    /// `setSplitterProportionKey`.
    proportion_key: SharedString,
    /// The dialog's OK button.
    ok: DialogResult,
    keys: Option<ButtonKeys>,
}

/// `MyListCellRenderer`.
fn cell(items: &Items, preview_chars: usize, row: &ListRow, height: f32, cx: &App) -> Option<ColoredCell> {
    let theme = cx.theme();
    let text = items.borrow().get(row.item)?.short_text(preview_chars);
    // `ColoredListCellRenderer.append`: a selected row's text is all in the selection's color.
    let color = |plain: gpui::Hsla| if row.is_selected { list_selection_foreground(theme) } else { plain };
    let digits = row.count.to_string().len();
    let grayed = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x6F737A);
    let cell = ColoredCell::new(height)
        .font(CellFont::editor(cx))
        .ipad(CELL_PADDING, CELL_PADDING)
        .icon(jolt_ui::icons::file_types::TEXT)
        .append(Fragment::new(format!("{:<digits$}  ", row.row + 1), color(grayed)))
        .append(Fragment::new(text, color(jolt_ui::current_theme::editor::foreground(theme))));
    Some(jolt_ui::speed_search::highlight(cell, 2, row.matcher.as_deref()))
}

impl ContentChooser {
    /// Offers `texts`; `remove` forgets the one at an index. A chosen text closes the dialog with `ok`.
    pub fn new(
        texts: Vec<SharedString>,
        remove: impl Fn(usize, &mut App) + 'static,
        proportion_key: SharedString,
        ok: DialogResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items: Items = Rc::new(RefCell::new(texts.into_iter().map(|text| Rc::new(Item::new(text))).collect()));
        let preview_chars = Rc::new(Cell::new(80));
        let height = ColoredCell::preferred_height_in(&CellFont::editor(cx), cx);
        let this = cx.weak_entity();
        let list = cx.new(|cx| {
            let (shown, chars) = (items.clone(), preview_chars.clone());
            let renderer = move |row: &ListRow, _: &mut Window, cx: &mut App| {
                let height = height.max(f32::from(jolt_ui::current_theme::list::row_height(cx.theme())));
                cell(&shown, chars.get(), row, height, cx).map_or_else(jolt_ui::tree::paint_nothing, jolt_ui::tree::paint_element)
            };
            let (searched, search_chars) = (items.clone(), preview_chars.clone());
            let mut list = JbList::new(items.borrow().len(), height, renderer, cx)
                .with_default_border()
                .with_background(jolt_ui::current_theme::editor::background)
                .with_horizontal_scrollbar(cx)
                .with_filter(move |item| searched.borrow().get(item).map(|it| it.short_text(search_chars.get())).unwrap_or_default(), cx)
                .with_scrolling_actions(true, cx)
                .on_key(move |stroke, is_searching, window, cx| {
                    // The toolbar's buttons change the chooser themselves.
                    let is_erasing = is_searching && stroke.key == "backspace" && !stroke.modifiers.modified();
                    let keys = this.read_with(cx, |this, _| this.keys.clone()).ok().flatten().filter(|_| !is_erasing);
                    keys.is_some_and(|keys| keys(stroke, window, cx))
                        || this.update(cx, |this, cx| this.key(stroke, is_searching, window, cx)).unwrap_or_default()
                })
                .with_first_selected(cx);
            let (measured, chars) = (items.clone(), preview_chars.clone());
            list.set_cell_width(move |row, window, cx| {
                cell(&measured, chars.get(), row, height, cx).map_or(0., |cell| cell.preferred_width(window, cx))
            });
            // The dialog packs before its size tells how many characters fit.
            list.measure_rows(window, cx);
            list
        });
        cx.subscribe_in(&list, window, |this, _, _: &ListSelectionChanged, window, cx| this.update_soon(window, cx)).detach();
        cx.subscribe_in(&list, window, |this, _, _: &RowDoubleClicked, window, cx| {
            let ok = this.ok;
            window.defer(cx, move |window, cx| DialogWrapper::close_window(ok, window, cx));
        })
        .detach();
        let text = items.borrow().first().map(|item| convert_line_separators(&item.long, "\n")).unwrap_or_default();
        let viewer = cx.new(|cx| Editor::text_viewer(&text, window, cx));
        Self { items, remove: Rc::new(remove), list, viewer, preview_chars, update: None, proportion_key, ok, keys: None }
    }

    /// `getPreferredFocusedComponent`.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.list.focus_handle(cx)
    }

    /// The splitter's minimum size: the toolbar over the scroll pane, and nothing below the divider.
    pub fn minimum_size() -> gpui::Size<f32> {
        size(SCROLL_PANE_MINIMUM, Self::first_minimum() + jolt_ui::splitter::PLAIN_DIVIDER_WIDTH)
    }

    fn first_minimum() -> f32 {
        action_toolbar::MINIMUM_BUTTON_SIZE + TOOLBAR_LINE + SCROLL_PANE_MINIMUM
    }

    /// The chosen texts, by their index (`getSelectedContents`).
    pub fn selected(&self, cx: &App) -> Vec<usize> {
        self.list.read(cx).selected_items()
    }

    /// `getSelectedText`.
    pub fn selected_text(&self, cx: &App) -> String {
        let items = self.items.borrow();
        let texts = self.selected(cx).into_iter().filter_map(|index| items.get(index));
        texts.map(|item| convert_line_separators(&item.long, "\n")).collect::<Vec<_>>().join("\n")
    }

    /// `updateViewerForSelection`, a while after the selection's last change.
    fn update_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UPDATE_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                if this.items.borrow().is_empty() {
                    return;
                }
                let text = this.selected_text(cx);
                // The focus would go with the old viewer.
                if jolt_ui::popup_window::contains_focus(&this.viewer.focus_handle(cx), window, cx) {
                    window.focus(&this.focus_handle(cx), cx);
                }
                this.viewer = cx.new(|cx| Editor::text_viewer(&text, window, cx));
                cx.notify();
            })
            .ok();
        }));
    }

    /// `deleteSelectedItems`.
    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let last_visible = self.list.read(cx).last_visible_row(cx);
        let selected = self.selected(cx);
        for &index in selected.iter().rev() {
            self.items.borrow_mut().remove(index);
            (self.remove.clone())(index, cx);
        }
        let count = self.items.borrow().len();
        if count == 0 {
            return window.defer(cx, |window, cx| DialogWrapper::close_window(DialogResult::Cancel, window, cx));
        }
        self.list.update(cx, |list, cx| {
            list.refill(count, window, cx);
            // The first one's index, though it goes by rows (`setSelectedIndex` ignores one past the end).
            let row = selected.first().map_or(0, |&first| first.min(count - 1));
            if row < list.row_count() {
                list.select(Some(row), cx);
            }
            if let Some(last) = last_visible.and_then(|row| Some(row.min(list.row_count().checked_sub(1)?))) {
                list.ensure_visible(last, cx);
            }
        });
        self.update_soon(window, cx);
    }

    /// The list's key listener.
    fn key(&mut self, stroke: &gpui::Keystroke, is_searching: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let close = |result, window: &mut Window, cx: &mut Context<Self>| {
            // Once the key is over, which would otherwise get to the editor.
            window.defer(cx, move |window, cx| DialogWrapper::close_window(result, window, cx));
        };
        // `doCopyToClipboardAction`.
        if ActionKeystrokes::matches("$Copy", stroke, cx) {
            let text = self.selected_text(cx);
            if !text.is_empty() {
                clipboard::write(text, cx);
            }
            return true;
        }
        match stroke.key.as_str() {
            "delete" => self.delete_selected(window, cx),
            "enter" => close(self.ok, window, cx),
            _ => {
                let digit = stroke.key_char.as_deref().and_then(|key| key.parse::<usize>().ok()).filter(|digit| *digit < 10);
                let Some(digit) = digit.filter(|_| !is_searching && !stroke.modifiers.control && !stroke.modifiers.platform) else {
                    return false;
                };
                let index = if digit == 0 { 9 } else { digit - 1 };
                if index >= self.items.borrow().len() {
                    return false;
                }
                self.list.update(cx, |list, cx| list.select(Some(index), cx));
                close(self.ok, window, cx);
            }
        }
        true
    }
}

impl Render for ContentChooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| {
            // `componentResized`: as many characters as fit, and ten more.
            let char_width = CellFont::editor(cx).char_width('i', window).trunc().max(1.);
            this.preview_chars.set((f32::from(area.width) / char_width) as usize + 10);
            let weak = cx.weak_entity();
            let list = this.list.read(cx);
            // `RemoveButton.isEnabled`.
            let can_remove = list.row_count() > 0;
            let remove = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| this.delete_selected(window, cx)).ok();
            };
            let (toolbar, keys) =
                ToolbarDecorator::buttons_only("content-chooser").button(DecoratorButton::Remove, can_remove, remove).actions_panel(cx);
            this.keys = Some(keys);
            let theme = cx.theme();
            let border = theme.color_or("Borders.color", 0x393B40);
            let first = div().size_full().flex().flex_col().child(toolbar).child(div().flex_1().min_h_0().child(this.list.clone()));
            let second = div().size_full().border_1().border_color(border).child(this.viewer.clone());
            let proportion = AppProperties::get(&this.proportion_key).and_then(|value| value.as_f64());
            let key = this.proportion_key.clone();
            Splitter::new("content-chooser-splitter", true, proportion.map_or(PROPORTION, |value| value as f32), first, second)
                .plain_divider()
                .minimum_sizes(Self::first_minimum(), 0.)
                .on_moved(move |proportion, _| AppProperties::set(&key, serde_json::json!(proportion)))
                .into_any_element()
        }))
    }
}

/// `PasteFromHistoryAction`: asks which of the last copied texts to paste into what has the focus in `window`.
pub(crate) fn paste_from_history(root: &std::path::Path, window: &mut Window, cx: &mut App) {
    let entries = Rc::new(RefCell::new(clipboard::entries(cx)));
    if entries.borrow().is_empty() {
        return;
    }
    let (cancel, simple, paste) = (DialogResult::Button(0), DialogResult::Button(1), DialogResult::Button(2));
    let texts = entries.borrow().iter().map(|entry| entry.text.clone()).collect();
    let remaining = entries.clone();
    let remove = move |index: usize, cx: &mut App| {
        let entry = remaining.borrow_mut().remove(index);
        clipboard::forget(&entry, cx);
    };
    let chooser = cx.new(|cx| ContentChooser::new(texts, remove, format!("{PASTE_KEY}.splitter").into(), paste, window, cx));
    let text = |id: &str, fallback: &str, cx: &App| ActionTexts::text(id, None, cx).unwrap_or_else(|| fallback.into());
    let buttons = vec![
        DialogButton::new("Cancel"),
        DialogButton::new(text("EditorPasteSimple", "Paste as Plain Text", cx)),
        DialogButton::default(text("EditorPaste", "Paste", cx)),
    ];
    let parent = window.window_handle();
    let checked = chooser.clone();
    let options = DialogOptions {
        buttons,
        button_order: ButtonOrder::Reversed,
        focus: Some(chooser.read(cx).focus_handle(cx)),
        help: Some("ixPasteSelected"),
        content_min_size: Some(ContentChooser::minimum_size()),
        place: Some(jolt_settings::window_state::dialog_place(root, PASTE_KEY, window, cx)),
        // `doOKAction`.
        before_close: Some(Rc::new(move |result, _, cx| result != paste || !checked.read(cx).selected(cx).is_empty())),
        ..DialogOptions::new("Choose Content to Paste", chooser.clone(), SIZE)
    };
    let on_close = move |result: DialogResult, cx: &mut App| {
        if result != simple && result != paste || result == cancel {
            return;
        }
        match chooser.read(cx).selected(cx)[..] {
            [] => return,
            [index] => {
                let Some(entry) = entries.borrow().get(index).cloned() else { return };
                clipboard::bring_back(&entry, cx);
            }
            _ => clipboard::write(chooser.read(cx).selected_text(cx), cx),
        }
        let id = if result == simple { "EditorPasteSimple" } else { "$Paste" };
        parent.update(cx, |_, window, cx| window.dispatch_action(Box::new(PerformAction { id: id.into() }), cx)).ok();
    };
    DialogWrapper::open(options, window, on_close, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_shows_the_beginning_of_its_text() {
        let item = Item::new("fn a() {\r\n\tb();\r\n}".into());
        assert_eq!(item.short_text(80), "fn a() {⏎\tb();⏎}");
        let item = Item::new("one\ntwo three".into());
        assert_eq!(item.short_text(7), "one⏎two...");
        // Hardly less room keeps it, and more takes it anew.
        assert_eq!(item.short_text(10), "one⏎two...");
        assert_eq!(item.short_text(20), "one⏎two three");
        assert_eq!(item.short_text(5), "one⏎two three");
    }
}
