// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/editor/EditorTabsConfigurable.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt

use super::language_boxes;
use crate::{
    PreviewTabs,
    form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, Cell, Row, SMALL_ROW_GAP, layout},
    text::message,
};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::advanced_settings::KEEP_PINNED_TABS_ON_LEFT;
use jolt_ui::{
    checkbox::RadioGroup,
    combo_box::{ComboBox, ComboBoxEvent},
    form::field_width,
    int_text_field::{self, IntTextField},
    text_field::{TextField, TextFieldEvent},
};

const BUNDLE: &str = "messages.ApplicationBundle";
/// `ide.max.editor.tabs`.
const LIMITS: std::ops::RangeInclusive<i32> = 1..=100;
const PLACEMENT: &str = "combobox.editor.tab.placement";
const ROWS: &str = "button.group.title.show.tabs.in";
const CLOSE_BUTTON: &str = "tabs.close.button.placement";
const PREVIEW: &str = "checkbox.smart.tab.preview";
const LIMIT: &str = "editbox.tab.limit";
const OVER_LIMIT: &str = "label.when.number.of.opened.editors.exceeds.tab.limit";
const ON_CLOSE: &str = "label.when.closing.active.editor";
/// The texts on the page, but those of the lists.
const KEYS: [&str; 23] = [
    PLACEMENT,
    ROWS,
    "radio.one.row",
    "radio.scroll.tabs.panel",
    "radio.squeeze.tabs",
    "radio.multiple.rows",
    "checkbox.show.pinned.tabs.in.a.separate.row",
    "checkbox.show.file.icon.in.editor.tabs",
    "checkbox.show.file.extension.in.editor.tabs",
    "checkbox.show.directory.for.non.unique.files",
    "checkbox.mark.modified.tabs",
    "checkbox.show.tabs.tooltips",
    CLOSE_BUTTON,
    "checkbox.sort.tabs.alphabetically",
    "checkbox.open.new.tabs.at.the.end",
    PREVIEW,
    LIMIT,
    OVER_LIMIT,
    "radio.close.non.modified.files.first",
    "radio.close.less.frequently.used.files",
    ON_CLOSE,
    "radio.activate.left.neighbouring.tab",
    "radio.activate.right.neighbouring.tab",
];
const POSITIONS: [&str; 5] = ["top", "left", "bottom", "right", "none"];
const BUTTONS: [&str; 3] = ["right", "left", "none"];

/// The tab to select when the selected one is closed (`UISettingsState.activeRightEditorOnClose` and `activeMruEditorOnClose`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NextTab {
    #[default]
    Left,
    Right,
    Recent,
}

impl NextTab {
    const KEYS: [(Self, &str); 3] = [
        (Self::Left, "radio.activate.left.neighbouring.tab"),
        (Self::Right, "radio.activate.right.neighbouring.tab"),
        (Self::Recent, "radio.activate.most.recently.opened.tab"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TabOptions {
    pub placement: usize,
    pub close: usize,
    pub icons: bool,
    pub extensions: bool,
    /// `UISettings.showDirectoryForNonUniqueFilenames`.
    pub directories: bool,
    pub limit: usize,
    /// `scrollTabLayoutInEditor`.
    pub one_row: bool,
    /// `hideTabsIfNeeded`: tabs in one row that don't fit go out of view, and get narrower otherwise.
    pub scroll: bool,
    /// `showPinnedTabsInASeparateRow`.
    pub pinned_apart: bool,
    /// `markModifiedTabsWithAsterisk`.
    pub mark_modified: bool,
    /// `showTabsTooltips`.
    pub tooltips: bool,
    /// `sortTabsAlphabetically`.
    pub sorted: bool,
    /// `alwaysKeepTabsAlphabeticallySorted`: also after a tab was dragged.
    pub keep_sorted: bool,
    /// `openTabsAtTheEnd`.
    pub open_at_end: bool,
    /// `closeNonModifiedFilesFirst`: which tabs go when there are too many.
    pub unchanged_first: bool,
    pub on_close: NextTab,
}
impl Default for TabOptions {
    /// As in `UISettingsState`, but that modified tabs are marked.
    fn default() -> Self {
        Self {
            placement: 0,
            close: 0,
            icons: true,
            extensions: true,
            directories: true,
            limit: 30,
            one_row: true,
            scroll: true,
            pinned_apart: false,
            mark_modified: true,
            tooltips: true,
            sorted: false,
            keep_sorted: false,
            open_at_end: false,
            unchanged_first: false,
            on_close: NextTab::Left,
        }
    }
}
impl gpui::Global for TabOptions {}
impl TabOptions {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
    pub fn vertical(self) -> bool {
        matches!(self.placement, 1 | 3)
    }
    pub fn hidden(self) -> bool {
        self.placement == 4
    }
    /// `TabLayout.showPinnedTabsSeparately`.
    pub fn shows_pinned_apart(self) -> bool {
        self.pinned_apart && KEEP_PINNED_TABS_ON_LEFT.is_on()
    }
    /// `JBTabsImpl.isSingleRow`.
    pub fn single_row(self) -> bool {
        self.one_row || self.vertical()
    }
    /// `TabLayout.isScrollable` of the layout that `EditorTabs.createRowLayout` makes.
    pub fn scrolls(self) -> bool {
        self.vertical() || self.one_row && self.scroll
    }
    /// `EditorWindow.updateTabsVisibility`: whether the editors show without their tabs.
    pub fn hides_tabs(cx: &gpui::App) -> bool {
        Self::get(cx).hidden() || jolt_ui::ide_scale::is_presentation_mode(cx)
    }
    pub fn after(self) -> bool {
        matches!(self.placement, 2 | 3)
    }
    pub fn load(v: &serde_json::Value) -> Self {
        let mut opts = Self::default();
        opts.placement = POSITIONS.iter().position(|s| v["placement"] == *s).unwrap_or_default();
        opts.close = BUTTONS.iter().position(|s| v["close"] == *s).unwrap_or_default();
        for (name, value) in opts.switches() {
            *value = v[name].as_bool().unwrap_or(*value);
        }
        opts.limit = v["limit"].as_u64().unwrap_or(opts.limit as u64).clamp(1, 100) as usize;
        opts.on_close = serde_json::from_value(v["onClose"].clone()).unwrap_or_default();
        opts
    }
    pub fn json(mut self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "placement": POSITIONS[self.placement],
            "close": BUTTONS[self.close],
            "limit": self.limit,
            "onClose": self.on_close,
        });
        for (name, on) in self.switches() {
            value[name] = (*on).into();
        }
        value
    }
    /// Those that are on or off, with their names in the settings file.
    fn switches(&mut self) -> [(&'static str, &mut bool); 12] {
        [
            ("icons", &mut self.icons),
            ("extensions", &mut self.extensions),
            ("directories", &mut self.directories),
            ("oneRow", &mut self.one_row),
            ("scroll", &mut self.scroll),
            ("pinnedApart", &mut self.pinned_apart),
            ("markModified", &mut self.mark_modified),
            ("tooltips", &mut self.tooltips),
            ("sorted", &mut self.sorted),
            ("keepSorted", &mut self.keep_sorted),
            ("openAtEnd", &mut self.open_at_end),
            ("unchangedFirst", &mut self.unchanged_first),
        ]
    }
}

pub struct TabsPage {
    placement: Entity<ComboBox>,
    close: Entity<ComboBox>,
    limit: Entity<TextField>,
    /// What the boxes and buttons say; the lists and the field have their values themselves.
    options: TabOptions,
    preview: bool,
    width: f32,
    preferred: f32,
    _subscriptions: Vec<Subscription>,
}
pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let recent = NextTab::KEYS[2].1;
    let texts = KEYS.iter().chain([&recent]).map(|key| plain(message(BUNDLE, key, cx))).collect();
    texts
}
/// A text without the tag that lets Swing wrap it.
fn plain(text: SharedString) -> SharedString {
    match text.strip_prefix("<html>").and_then(|text| text.strip_suffix("</html>")) {
        Some(inner) => SharedString::from(inner.to_owned()),
        None => text,
    }
}
fn combo(items: &[&str], selected: usize, cx: &mut Context<TabsPage>) -> Entity<ComboBox> {
    let choices = items.iter().map(|name| message(BUNDLE, &format!("combobox.tab.placement.{name}"), cx)).collect();
    cx.new(|cx| ComboBox::new(choices, selected, cx))
}
impl TabsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let opts = TabOptions::get(cx);
        let placement = combo(&POSITIONS, opts.placement, cx);
        let close = combo(&BUTTONS, opts.close, cx);
        let limit = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&opts.limit.to_string(), cx);
            field
        });
        let subscriptions = vec![
            cx.subscribe(&placement, |page: &mut Self, _, _: &ComboBoxEvent, cx| page.enable_close(cx)),
            cx.subscribe(&close, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
            cx.subscribe(&limit, |_, _, _: &TextFieldEvent, cx| cx.notify()),
        ];
        let mut page = Self {
            placement,
            close,
            limit,
            options: opts,
            preview: cx.try_global::<PreviewTabs>().is_some_and(|v| v.0),
            width: 0.,
            preferred: 0.,
            _subscriptions: subscriptions,
        };
        page.enable_close(cx);
        page
    }
    /// `enableIfTabsVisible` of the button's combo box.
    fn enable_close(&mut self, cx: &mut Context<Self>) {
        let has_tabs = !self.options(cx).hidden();
        self.close.update(cx, |close, cx| close.set_enabled(has_tabs, cx));
        cx.notify();
    }
    fn options(&self, cx: &App) -> TabOptions {
        let current = TabOptions::get(cx);
        let limit = int_text_field::value(&self.limit, Some(&LIMITS), cx).map_or(current.limit, |limit| limit as _);
        TabOptions {
            placement: self.placement.read(cx).selected(),
            close: self.close.read(cx).selected(),
            limit,
            // It isn't on the page.
            keep_sorted: current.keep_sorted,
            ..self.options
        }
    }
    pub fn set_width(&mut self, width: f32) {
        self.width = width
    }
    pub fn preferred_width(&self) -> f32 {
        self.preferred
    }
    pub fn is_modified(&self, cx: &App) -> bool {
        let options = TabOptions::get(cx);
        self.options(cx) != options
            || int_text_field::is_changed(&self.limit, options.limit, cx)
            || self.preview != cx.try_global::<PreviewTabs>().is_some_and(|v| v.0)
    }
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let mut options = self.options(cx);
        // `resetAlwaysKeepSorted`.
        options.keep_sorted &= options.sorted;
        cx.set_global(options);
        cx.set_global(PreviewTabs(self.preview));
        cx.refresh_windows()
    }
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify()
    }
}
impl Render for TabsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.options(cx);
        let (visible, horizontal) = (!options.hidden(), !options.hidden() && !options.vertical());
        let toggle = |key: &'static str, group: Option<&RadioGroup>, state, set: fn(&mut TabOptions, bool), cx: &mut Context<Self>| {
            let text = plain(message(BUNDLE, key, cx));
            language_boxes::check(key, text, group, state, move |page: &mut Self, on| set(&mut page.options, on), window, cx)
        };
        let check =
            |key, (value, enabled), set, cx: &mut Context<Self>| Row::new(vec![toggle(key, None, (value, enabled), set, cx)]).indent(1);
        let radio = |key, group: &RadioGroup, state, set, cx: &mut Context<Self>| {
            Row::new(vec![toggle(key, Some(group), state, set, cx)]).indent(2)
        };
        let choice = |key, combo: &Entity<ComboBox>, cx: &mut Context<Self>| {
            let text = message(BUNDLE, key, cx);
            let cell = Cell::combo(combo.clone(), combo.read(cx).preferred_width(window, cx)).searchable(text.clone());
            Row::labeled(format!("{text}:"), vec![cell]).indent(1)
        };
        // `buttonsGroup`.
        let title = |key, cx: &mut Context<Self>| {
            let text = message(BUNDLE, key, cx);
            let label = Cell::label(text.clone(), window, cx).searchable(text).no_bottom_gap();
            Row::new(vec![label]).bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP).indent(1)
        };
        let [rows, fit, over_limit, on_close] = std::array::from_fn(|_| RadioGroup::default());
        let fits = horizontal && options.one_row;
        let preview = message(BUNDLE, PREVIEW, cx);
        let preview =
            language_boxes::check(PREVIEW, preview, None, (self.preview, true), |page: &mut Self, on| page.preview = on, window, cx);
        let width = field_width(4, window, cx);
        let limit = message(BUNDLE, LIMIT, cx);
        let limit_field = Cell::field(IntTextField::new(self.limit.clone(), width).range(LIMITS), width).searchable(limit.clone());
        let mut rows = vec![
            Row::group(message(BUNDLE, "group.tab.appearance", cx)),
            choice(PLACEMENT, &self.placement, cx).independent().bottom_gap(SMALL_ROW_GAP),
            title(ROWS, cx),
            radio("radio.one.row", &rows, (options.one_row, horizontal), |options, _| options.one_row = true, cx),
            radio("radio.scroll.tabs.panel", &fit, (options.scroll, fits), |options, _| options.scroll = true, cx).indent(3),
            radio("radio.squeeze.tabs", &fit, (!options.scroll, fits), |options, _| options.scroll = false, cx).indent(3),
            radio("radio.multiple.rows", &rows, (!options.one_row, horizontal), |options, _| options.one_row = false, cx)
                .bottom_gap(SMALL_ROW_GAP),
            check(
                "checkbox.show.pinned.tabs.in.a.separate.row",
                (options.pinned_apart, horizontal && KEEP_PINNED_TABS_ON_LEFT.is_on()),
                |options, on| options.pinned_apart = on,
                cx,
            ),
            check("checkbox.show.file.icon.in.editor.tabs", (options.icons, visible), |options, on| options.icons = on, cx),
            check("checkbox.show.file.extension.in.editor.tabs", (options.extensions, visible), |options, on| options.extensions = on, cx),
            check(
                "checkbox.show.directory.for.non.unique.files",
                (options.directories, visible),
                |options, on| options.directories = on,
                cx,
            ),
            check("checkbox.mark.modified.tabs", (options.mark_modified, visible), |options, on| options.mark_modified = on, cx),
            check("checkbox.show.tabs.tooltips", (options.tooltips, visible), |options, on| options.tooltips = on, cx),
            choice(CLOSE_BUTTON, &self.close, cx).label_enabled(visible).top_gap(SMALL_ROW_GAP),
            Row::group(message(BUNDLE, "group.tab.order", cx)),
            check("checkbox.sort.tabs.alphabetically", (options.sorted, true), |options, on| options.sorted = on, cx),
            check("checkbox.open.new.tabs.at.the.end", (options.open_at_end, true), |options, on| options.open_at_end = on, cx),
            Row::group(message(BUNDLE, "group.tab.opening.policy", cx)),
            Row::new(vec![preview]).indent(1),
            Row::comment_wrapped(&message(BUNDLE, "checkbox.smart.tab.preview.inline.help", cx), 70, true, window, cx).indent(1),
            Row::group(message(BUNDLE, "group.tab.closing.policy", cx)),
            Row::labeled(limit, vec![limit_field]).indent(1),
            title(OVER_LIMIT, cx),
            radio(
                "radio.close.non.modified.files.first",
                &over_limit,
                (options.unchanged_first, true),
                |options, _| options.unchanged_first = true,
                cx,
            ),
            radio(
                "radio.close.less.frequently.used.files",
                &over_limit,
                (!options.unchanged_first, true),
                |options, _| options.unchanged_first = false,
                cx,
            )
            .bottom_gap(SMALL_ROW_GAP),
            title(ON_CLOSE, cx),
        ];
        rows.extend(NextTab::KEYS.map(|(next, key)| {
            let set: fn(&mut TabOptions, bool) = match next {
                NextTab::Left => |options, _| options.on_close = NextTab::Left,
                NextTab::Right => |options, _| options.on_close = NextTab::Right,
                NextTab::Recent => |options, _| options.on_close = NextTab::Recent,
            };
            radio(key, &on_close, (options.on_close == next, true), set, cx)
        }));
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred {
            self.preferred = width;
            cx.notify()
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_bound_tab_preferences() {
        let opts = TabOptions::load(&serde_json::json!({"placement":"left","close":"none","limit":999}));
        assert!(opts.vertical());
        assert_eq!(opts.limit, 100);
        assert_eq!(opts.close, 2);
        assert!(TabOptions::load(&opts.json()) == opts);
        let opts = TabOptions { tooltips: false, sorted: true, on_close: NextTab::Recent, ..opts };
        assert!(TabOptions::load(&opts.json()) == opts);
        assert!(TabOptions::load(&serde_json::Value::Null) == TabOptions::default());
    }
}
