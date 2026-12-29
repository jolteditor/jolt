// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/openapi/options/advanced/AdvancedSettingsConfigurable.kt.

//! Advanced Settings: a list of small options in groups, with a field to search it.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Subscription,
    Task, Window, div, px,
};
use jolt_ui::advanced_settings::{GROUPS, Setting, Value, group_bundle};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::{BorderedField, FIELD_INSETS, field_width};
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::marked_label::{Marked, MarkedLabel};
use jolt_ui::scrollbar::{Scrollbar, THICKNESS, for_handle, for_handle_horizontal, scroll_pane};
use jolt_ui::search_history::SearchHistory;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActionButton, ActiveTheme as _};

use super::editor_general::{TINY, field};
use crate::form::{COMPONENT_GAP, Cell, DEFAULT_GAP, Padding, Row, SMALL_GAP, layout};
use crate::search::{has_words, markup_ranges, processed_words};
use crate::text::{message, optional_message};

pub const ID: &str = "advanced.settings";

const BUNDLE: &str = "messages.ApplicationBundle";
/// `searchAlarm`'s delay.
const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// `AllIcons.Diff.Revert`, its size, and the least size of its button, which has room for a border.
const REVERT: &str = "expui/diff/revert@14x14.svg";
const REVERT_ICON: f32 = 14.;
const REVERT_SIZE: f32 = REVERT_ICON + 4.;
/// `DEFAULT_COMMENT_WIDTH`.
const COMMENT_WIDTH: usize = 70;

enum Input {
    Flag(bool),
    Number(Entity<TextField>),
    Choice(Entity<ComboBox>),
}

/// `SettingsRow`.
struct SettingRow {
    setting: &'static Setting,
    title: SharedString,
    trailing: Option<SharedString>,
    description: Option<SharedString>,
    input: Input,
    /// Whether the search has found it.
    shown: bool,
    label: MarkedLabel,
}

/// `SettingsGroup`.
struct SettingsGroup {
    title: SharedString,
    rows: Vec<SettingRow>,
    shown: bool,
    label: MarkedLabel,
}

/// `AdvancedSettingsConfigurable`.
pub struct AdvancedSettingsPage {
    groups: Vec<SettingsGroup>,
    search: Entity<TextField>,
    history: Entity<SearchHistory>,
    alarm: Option<Task<()>>,
    only_modified: bool,
    nothing_found: bool,
    scroll: (ScrollHandle, Entity<Scrollbar>, Entity<Scrollbar>),
    width: f32,
    _subscriptions: Vec<Subscription>,
}

fn title(setting: &Setting, cx: &mut App) -> SharedString {
    message(setting.bundle, &format!("advanced.setting.{}", setting.id), cx)
}

fn description(setting: &Setting, cx: &App) -> Option<SharedString> {
    optional_message(setting.bundle, &format!("advanced.setting.{}.description", setting.id), cx)
}

fn trailing(setting: &Setting, cx: &App) -> Option<SharedString> {
    optional_message(setting.bundle, &format!("advanced.setting.{}.trailingLabel", setting.id), cx)
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits = Vec::new();
    for (group, settings) in GROUPS {
        hits.push(message(group_bundle(group), group, cx));
        for setting in *settings {
            hits.push(title(setting, cx));
            hits.extend(description(setting, cx));
            hits.extend(trailing(setting, cx));
            hits.extend(setting.choices.iter().map(|choice| message(choice.bundle, choice.key, cx)));
        }
    }
    hits
}

/// `updateMatchText`.
fn marked(lines: &[&str], filter: &str) -> MarkedLabel {
    let ranges = if filter.trim().is_empty() { vec![Vec::new(); lines.len()] } else { markup_ranges(lines, filter) };
    let mut lines = lines.iter().zip(ranges).map(|(line, ranges)| Marked::new((*line).to_owned(), ranges));
    let label = MarkedLabel::new(lines.next().unwrap_or_default());
    match lines.next() {
        Some(code) => label.code(code),
        None => label,
    }
}

impl SettingRow {
    fn new(setting: &'static Setting, subscriptions: &mut Vec<Subscription>, cx: &mut Context<AdvancedSettingsPage>) -> Self {
        let value = setting.value();
        let input = match value {
            Value::Flag(on) => Input::Flag(on),
            Value::Number(number) => {
                let field = field(&number.to_string(), cx);
                subscriptions.push(cx.subscribe(&field, |_, _, _: &TextFieldEvent, cx| cx.notify()));
                Input::Number(field)
            }
            Value::Choice(index) => {
                let items = setting.choices.iter().map(|choice| message(choice.bundle, choice.key, cx)).collect();
                let combo = cx.new(|cx| {
                    let mut combo = ComboBox::new(items, index, cx);
                    combo.set_default_renderer();
                    combo
                });
                subscriptions.push(cx.subscribe(&combo, |_, _, ComboBoxEvent::Changed(_), cx| cx.notify()));
                Input::Choice(combo)
            }
        };
        let title = title(setting, cx);
        // A check box has its title itself, the others a label before them.
        let title = if matches!(input, Input::Flag(_)) { title } else { format!("{title}:").into() };
        Self {
            setting,
            trailing: trailing(setting, cx),
            description: description(setting, cx),
            input,
            shown: true,
            label: marked(&[&title], ""),
            title,
        }
    }

    /// Whether the input has the text of `value`.
    fn has(&self, value: Value, cx: &App) -> bool {
        match (&self.input, value) {
            (Input::Flag(on), Value::Flag(value)) => *on == value,
            (Input::Number(field), Value::Number(value)) => !int_text_field::is_changed(field, value, cx),
            (Input::Choice(combo), Value::Choice(value)) => combo.read(cx).selected() == value,
            _ => false,
        }
    }

    fn show(&mut self, value: Value, cx: &mut App) {
        match (&mut self.input, value) {
            (Input::Flag(on), Value::Flag(value)) => *on = value,
            (Input::Number(field), Value::Number(value)) => field.update(cx, |field, cx| field.set_text(&value.to_string(), cx)),
            (Input::Choice(combo), Value::Choice(value)) => combo.update(cx, |combo, cx| combo.set_selected(value, cx)),
            _ => {}
        }
    }

    /// The input's value; none for a text that is no number.
    fn entered(&self, cx: &App) -> Option<Value> {
        match &self.input {
            Input::Flag(on) => Some(Value::Flag(*on)),
            Input::Number(field) => int_text_field::value(field, None, cx).map(Value::Number),
            Input::Choice(combo) => Some(Value::Choice(combo.read(cx).selected())),
        }
    }
}

impl AdvancedSettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut subscriptions = Vec::new();
        let mut groups: Vec<_> = GROUPS
            .iter()
            .map(|(key, settings)| {
                let title = message(group_bundle(key), key, cx);
                let rows = settings.iter().map(|setting| SettingRow::new(setting, &mut subscriptions, cx)).collect();
                SettingsGroup { label: marked(&[&title], ""), title, rows, shown: true }
            })
            .collect();
        groups.sort_by(|one, other| one.title.cmp(&other.title));
        let search = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_empty_text(message(BUNDLE, "search.advanced.settings", cx));
            field
        });
        subscriptions.push(cx.subscribe(&search, |page, _, _: &TextFieldEvent, cx| page.search_soon(cx)));
        let history = SearchHistory::new(&search, Vec::new(), cx);
        let scroll = ScrollHandle::new();
        let scroll = (scroll.clone(), for_handle(&scroll, cx), for_handle_horizontal(&scroll, cx));
        Self {
            groups,
            search,
            history,
            alarm: None,
            only_modified: false,
            nothing_found: false,
            scroll,
            width: 0.,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn rows(&self) -> impl Iterator<Item = &SettingRow> {
        self.groups.iter().flat_map(|group| &group.rows)
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.rows().any(|row| !row.has(row.setting.value(), cx))
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let entered: Vec<_> = self.rows().filter_map(|row| Some((row.setting, row.entered(cx)?))).collect();
        for (setting, value) in entered {
            setting.set(value, cx);
        }
        crate::save(cx);
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        for row in self.groups.iter_mut().flat_map(|group| &mut group.rows) {
            row.show(row.setting.value(), cx);
        }
        cx.notify();
    }

    /// `enableSearch`: shows what the dialog's search looks for, all if that is the page itself.
    pub fn show_found(&mut self, option: &str, cx: &mut Context<Self>) {
        let name = message(BUNDLE, "title.advanced.settings", cx).to_lowercase();
        self.apply_filter(if name.starts_with(&option.to_lowercase()) { "" } else { option }, false, cx);
    }

    fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.alarm = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            page.update(cx, |page, cx| page.update_search(cx)).ok();
        }));
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).text().to_owned();
        self.apply_filter(&text, self.only_modified, cx);
    }

    fn apply_filter(&mut self, filter: &str, only_modified: bool, cx: &mut Context<Self>) {
        let all = filter.trim().is_empty() && !only_modified;
        let words = processed_words(filter);
        let parts: Vec<&str> = filter.split(' ').collect();
        let mut found = false;
        for group in &mut self.groups {
            let has_title = has_words(&words, &group.title);
            group.shown = all || !only_modified && has_title;
            group.label = marked(&[&group.title], filter);
            for row in &mut group.rows {
                let has_text = has_words(&words, &row.title);
                let ids: Vec<&str> = row.setting.id.split('.').collect();
                let has_id = parts.iter().all(|part| ids.contains(part));
                row.shown = all || (has_title || has_text || has_id) && !(only_modified && row.has(row.setting.default, cx));
                if row.shown {
                    group.shown = true;
                    let shows_id = !all && has_id && !has_text;
                    let lines = [row.title.as_ref(), row.setting.id];
                    row.label = marked(if shows_id { &lines } else { &lines[..1] }, filter);
                }
            }
            found |= group.shown;
        }
        self.nothing_found = !found;
        cx.notify();
    }

    fn setting_rows(&self, group: usize, index: usize, window: &Window, cx: &mut Context<Self>) -> [Option<Row>; 2] {
        let row = &self.groups[group].rows[index];
        let page = cx.weak_entity();
        let mut cells = Vec::new();
        match &row.input {
            Input::Flag(on) => {
                let page = page.clone();
                let toggle = move |on: bool, _: &mut Window, cx: &mut App| {
                    let toggle = |page: &mut Self, cx: &mut Context<Self>| {
                        page.groups[group].rows[index].input = Input::Flag(on);
                        cx.notify();
                    };
                    page.update(cx, toggle).ok();
                };
                let check_box = CheckBox::new(row.setting.id, row.title.clone(), *on).on_toggle(toggle);
                cells.push(Cell::marked_checkbox(check_box, row.label.clone(), window, cx));
            }
            Input::Number(field) => {
                let width = field_width(TINY, window, cx);
                cells.push(Cell::field(IntTextField::new(field.clone(), width), width));
            }
            Input::Choice(combo) => {
                let width = combo.read(cx).preferred_width(window, cx);
                cells.push(Cell::combo(combo.clone(), width).searchable_items(super::appearance::items(combo, cx)));
            }
        }
        if let Some(trailing) = &row.trailing {
            cells.push(Cell::label(trailing.clone(), window, cx));
        }
        if !row.has(row.setting.default, cx) {
            let button = ActionButton::new(("reset", group * 100 + index), REVERT)
                .size(px(REVERT_SIZE))
                .icon_size(px(REVERT_ICON))
                .tooltip(message(BUNDLE, "button.advanced.settings.reset", cx))
                .on_click(move |_, _, cx| {
                    let reset = |page: &mut Self, cx: &mut Context<Self>| {
                        let row = &mut page.groups[group].rows[index];
                        row.show(row.setting.default, cx);
                        cx.notify();
                    };
                    page.update(cx, reset).ok();
                });
            cells.push(Cell::new(button, REVERT_SIZE, REVERT_SIZE, Padding::default(), None).without_gaps());
        }
        let cells = cells.into_iter().map(|cell| cell.gap(SMALL_GAP)).collect();
        let is_toggle = matches!(row.input, Input::Flag(_));
        let line = if is_toggle { Row::new(cells) } else { Row::headed(Cell::marked_label(&row.label, window, cx), cells) };
        let comment = row.description.as_ref().map(|text| Row::comment_wrapped(text, COMMENT_WIDTH, is_toggle, window, cx).indent(1));
        [Some(line.indent(1)), comment]
    }
}

impl Render for AdvancedSettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = message(BUNDLE, "checkbox.advanced.settings.modified", cx);
        let check_width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let only_modified = CheckBox::new("only-modified", text.clone(), self.only_modified).on_toggle(move |on, _, cx| {
            let toggle = |page: &mut Self, cx: &mut Context<Self>| {
                page.only_modified = on;
                page.update_search(cx);
            };
            page.update(cx, toggle).ok();
        });
        let check = Cell::checkbox(only_modified, check_width).searchable(text);
        let (field, has_text) = (self.search.clone(), !self.search.read(cx).text().is_empty());
        let clear = Extension::clear(has_text, move |_, cx| field.update(cx, |field, cx| field.set_text("", cx)));
        let search_width = self.width - DEFAULT_GAP - check.visible_width() + 2. * FIELD_INSETS;
        let search = BorderedField::new(self.search.clone(), search_width).history(&self.history, cx).with_extension(clear);
        let search = Cell::field(search, search_width);
        let mut head = vec![Row::new(vec![search, check]).independent()];
        if self.nothing_found {
            let text = message(BUNDLE, "search.advanced.settings.nothing.found", cx);
            // `NamedColorUtil.getInactiveTextColor`.
            let color = cx.theme().color_or("Component.infoForeground", 0x6F737A);
            head.push(Row::new(vec![Cell::label_colored(text, color, window, cx).centered(self.width)]));
        }
        let (head, _, head_height) = layout(head, Some(self.width), window, cx);

        let mut rows = Vec::new();
        for (index, group) in self.groups.iter().enumerate().filter(|(_, group)| group.shown) {
            // Only the first group has no gap above it, also where that one is hidden.
            if index > 0 && rows.is_empty() {
                rows.push(Row::new(Vec::new()));
            }
            rows.push(Row::marked_group(&group.label, window, cx));
            let shown = (0..group.rows.len()).filter(|row| group.rows[*row].shown);
            rows.extend(shown.flat_map(|row| self.setting_rows(index, row, window, cx)).flatten());
        }
        let (handle, vertical, horizontal) = &self.scroll;
        let room = self.width - if vertical.read(cx).takes_space(cx) { f32::from(THICKNESS) } else { 0. };
        let (form, width, height) = layout(rows, Some(room), window, cx);
        let form = div().relative().w(px(width.max(room))).h(px(height)).child(form);
        let pane = scroll_pane("advanced-settings", form, handle, vertical, horizontal, cx).size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().w_full().h(px(head_height)).child(head))
            .child(div().flex_1().min_h_0().w_full().py(px(COMPONENT_GAP)).child(pane))
    }
}

#[cfg(test)]
mod tests {
    use jolt_ui::advanced_settings::{
        AT_CARET, CYCLIC_SCROLLING, ENTIRE_LINE_ABOVE_CARET, HIDE_SELECTION_TOOLBAR, LINE_NUMBER_FONT_SIZE_DELTA, PASTE_COPIED_LINE,
    };

    use super::*;

    fn page(cx: &mut gpui::TestAppContext) -> Entity<AdvancedSettingsPage> {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        cx.new(AdvancedSettingsPage::new)
    }

    impl AdvancedSettingsPage {
        fn row(&mut self, setting: &Setting) -> &mut SettingRow {
            let mut rows = self.groups.iter_mut().flat_map(|group| &mut group.rows);
            rows.find(|row| row.setting.id == setting.id).expect("its row")
        }

        /// The ids that show, each after the title of its group.
        fn shown(&self) -> Vec<String> {
            let groups = self.groups.iter().filter(|group| group.shown);
            let lines = groups.flat_map(|group| {
                let ids = group.rows.iter().filter(|row| row.shown).map(|row| row.setting.id.to_owned());
                std::iter::once(group.title.to_string()).chain(ids)
            });
            lines.collect()
        }
    }

    #[gpui::test]
    fn keeps_what_was_changed(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        crate::storage::use_test_folder(folder.path().join("settings"));
        // As "Don't Show Toolbar" leaves it.
        jolt_ui::advanced_settings::load([(HIDE_SELECTION_TOOLBAR.id, "true")]);
        page(cx).update(cx, |page, cx| {
            assert!(!page.is_modified(cx));
            page.row(&HIDE_SELECTION_TOOLBAR).show(Value::Flag(false), cx);
            page.row(&LINE_NUMBER_FONT_SIZE_DELTA).show(Value::Number(2), cx);
            page.row(&PASTE_COPIED_LINE).show(Value::Choice(1), cx);
            assert!(page.is_modified(cx));
            assert_eq!((HIDE_SELECTION_TOOLBAR.is_on(), PASTE_COPIED_LINE.choice()), (true, ENTIRE_LINE_ABOVE_CARET));
            page.apply(cx);
            assert!(!page.is_modified(cx));
            assert_eq!(
                (HIDE_SELECTION_TOOLBAR.is_on(), LINE_NUMBER_FONT_SIZE_DELTA.count(), PASTE_COPIED_LINE.choice()),
                (false, 2, AT_CARET)
            );
            page.row(&CYCLIC_SCROLLING).show(Value::Flag(false), cx);
            page.reset(cx);
            assert!(!page.is_modified(cx) && CYCLIC_SCROLLING.is_on());
        });
        // They are there again after a start.
        let saved = std::fs::read_to_string(folder.path().join("settings/options.json")).expect("the settings");
        assert!(saved.contains(r#""editor.gutter.linenumber.font.size.delta": "2""#), "{saved}");
        assert!(!saved.contains("floating.codeToolbar.hide"), "{saved}");
        jolt_ui::advanced_settings::load([]);
    }

    #[gpui::test]
    fn shows_what_was_searched_for(cx: &mut gpui::TestAppContext) {
        page(cx).update(cx, |page, cx| {
            let all = page.shown();
            page.apply_filter("editor skip", false, cx);
            let ids = ["Editor", "editor.skip.copy.and.cut.for.empty.selection", "editor.skip.selecting.line.after.copy.empty.selection"];
            assert_eq!(page.shown(), ids);
            assert!(page.groups.iter().flat_map(|group| &group.rows).filter(|row| row.shown).all(|row| row.label.has_code()));
            // A group's title brings all that is in it.
            page.apply_filter("tabs", false, cx);
            assert_eq!(page.shown().len(), 9);
            page.apply_filter("zzz", false, cx);
            assert!(page.shown().is_empty() && page.nothing_found);
            page.show_found("advanced", cx);
            assert_eq!(page.shown(), all);
            assert!(!page.nothing_found);
        });
    }

    #[test]
    fn every_setting_has_its_texts() {
        let bundles = crate::registry::bundles();
        for (group, settings) in GROUPS {
            assert!(bundles.get(group_bundle(group), group).is_some(), "{group}");
            for setting in *settings {
                assert!(bundles.get(setting.bundle, &format!("advanced.setting.{}", setting.id)).is_some(), "{}", setting.id);
                for choice in setting.choices {
                    assert!(bundles.get(choice.bundle, choice.key).is_some(), "{}", choice.key);
                }
            }
        }
    }

    #[gpui::test]
    fn shows_only_what_differs_from_the_defaults(cx: &mut gpui::TestAppContext) {
        page(cx).update(cx, |page, cx| {
            page.apply_filter("", true, cx);
            assert!(page.shown().is_empty());
            page.row(&LINE_NUMBER_FONT_SIZE_DELTA).show(Value::Number(3), cx);
            page.row(&CYCLIC_SCROLLING).show(Value::Flag(false), cx);
            page.apply_filter("", true, cx);
            assert_eq!(page.shown().iter().filter(|line| line.contains('.')).count(), 2);
            page.apply_filter("line", true, cx);
            assert_eq!(page.shown(), ["Editor", "editor.gutter.linenumber.font.size.delta"]);
        });
    }

    #[gpui::test]
    fn the_search_waits_until_the_typing_stops(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| page.search.update(cx, |field, cx| field.set_text("zzz", cx)));
        cx.run_until_parked();
        assert!(!page.read_with(cx, |page, _| page.nothing_found));
        cx.advance_clock(SEARCH_DELAY);
        cx.run_until_parked();
        assert!(page.read_with(cx, |page, _| page.nothing_found));
    }
}
