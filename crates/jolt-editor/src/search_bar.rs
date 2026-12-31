// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/find/impl/FindInProjectSettingsBase.java
// - platform/lang-impl/src/com/intellij/find/EditorSearchSession.java
// - platform/lang-impl/src/com/intellij/find/SearchReplaceComponent.java
// - platform/lang-impl/src/com/intellij/find/SearchTextArea.java
// - platform/lang-impl/src/com/intellij/find/FindReplaceActionButton.kt
// - platform/lang-impl/src/com/intellij/find/FindAllAction.java
// - platform/lang-impl/src/com/intellij/find/editorHeaderActions/OccurrenceAction.java
// - platform/lang-impl/src/com/intellij/find/editorHeaderActions/StatusTextAction.java
// - platform/lang-impl/src/com/intellij/find/editorHeaderActions/ToggleScrollToResultsDuringTypingAction.kt
// - platform/lang-impl/src/com/intellij/find/editorHeaderActions/ShowFilterPopupGroup.java
// - platform/lang-impl/src/com/intellij/find/editorHeaderActions/ToggleFindInSelectionAction.java
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/FieldInplaceActionButtonLook.java
// - platform/util/ui/src/com/intellij/openapi/ui/Splitter.java (computeFirstComponentSize)

//! The editor's find and replace bar (`EditorSearchSession` and its `SearchReplaceComponent`), as
//! Islands shows it: a rounded box above the text holding the search field with its options, the
//! result count, the occurrence buttons and, in replace mode, the replace field and buttons.
//!
//! Its geometry follows the Swing layout: the box is inset (5, 9, 5, 9) in the header; each row
//! is 34 pixels; a 32 pixel mode toggle; then a splitter whose left side holds the fields at their
//! preferred width (or a third of the width when wider) and whose right side, 6 pixels in, holds
//! the toolbars.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, Global, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use jolt_ui::focus_order::FocusOrder;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, ContextMenu};
use jolt_ui::search_text_area::{self, Rows, SearchTextArea};
use jolt_ui::strings::format_int;
use jolt_ui::text_field::{TextField, TextFieldEvent, TextFieldStyle};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, PerformAction, Theme, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::Editor;
use crate::editor::find_next::FindNext;
use crate::search::{MATCHES_LIMIT, Search, SearchContext, SearchOptions};
use jolt_ui::list_popup::{ListEntry, ListItem};

/// The fields' border in Islands (`updateTextComponentBorder`): (2, 3) plus the empty insets
/// (`SEARCH_FIELD_EMPTY_INSETS`, 3), its ring painted on those (`paintComponentBorder`).
/// Compact mode leaves out the 2.
pub(crate) fn field_frame(theme: &Theme) -> search_text_area::Frame {
    let y = if theme.is_compact() { 3. } else { 5. };
    search_text_area::Frame { top: y, left: 6., bottom: y, right: 6. }
}

/// The find toolbar's insets (`ActionToolbarImpl`'s, and `getSearchToolbarBorder`'s in compact mode).
pub(crate) fn toolbar_insets(theme: &Theme) -> gpui::Edges<f32> {
    let wrapper = if theme.is_compact() { 1. } else { 0. };
    let insets = jolt_ui::action_toolbar::insets(theme);
    gpui::Edges { top: insets.top + wrapper, bottom: insets.bottom + wrapper, ..insets }
}

/// `getReplaceToolbarBorder`.
const REPLACE_TOOLBAR_Y: f32 = 2.;
/// `SearchReplaceComponent` turns islands on (`updateFieldsIslandsEnabled`); the icons panel has
/// been laid out again by the time the bar shows, so it keeps no room for the hidden clear button.
pub(crate) const FIELD_STYLE: search_text_area::Style =
    search_text_area::Style { islands: true, border: search_text_area::FieldBorder::Component, reserve_clear: false, new_line: true };
/// `SearchReplaceWrapper`'s border: (5, 9, 5, 9).
pub(crate) const TOP: f32 = 5.;
pub(crate) const SIDE: f32 = 9.;
/// The mode toggle's panel: a 26x24 toolbar button inside a (5, 3, 3, 3) border.
const MODE_PANEL: f32 = 32.;
/// The splitter's default proportion (`FindSplitterProportion`).
const PROPORTION: f32 = 0.33;
/// `LivePreviewController`: the search runs this long after the last keystroke.
pub(crate) const SEARCH_DELAY: Duration = Duration::from_millis(30);
/// `SearchTextArea`: room for its icons when capping the text's width.
pub(crate) const ALL_ICONS: f32 = 180.;
/// `SearchReplaceComponent`: the fields' text area is never narrower than this.
pub(crate) const MIN_TEXT: f32 = 150.;

/// The find settings shared by all editors (`FindManager.getFindInFileModel`): the last search
/// and its options.
#[derive(Clone)]
pub struct FindSettings {
    pub text: String,
    pub options: SearchOptions,
    /// `isScrollToResultsDuringTyping`: whether a search selects its match.
    pub scroll_to_results: bool,
}

impl Default for FindSettings {
    fn default() -> Self {
        Self { text: String::new(), options: Default::default(), scroll_to_results: true }
    }
}

impl Global for FindSettings {}

/// `FindAllAction`, which has no id of its own.
const FIND_ALL: &str = "FindAll";

pub enum SearchBarEvent {
    Close,
    /// `FindAllAction`: the text and its options, for the Find tool window.
    FindAll(String, SearchOptions),
}

/// A project's recent searches, replacements and directories searched, each newest first
/// (`FindInProjectSettings`).
pub type Recents = [Vec<String>; 3];

/// The [`Recents`] of the projects open, by their folder, and the project that each window shows.
#[derive(Default)]
pub struct FindHistory {
    projects: Vec<(MachinePathBuf, Recents)>,
    shown: Vec<(gpui::WindowId, MachinePathBuf)>,
}
impl Global for FindHistory {}
impl FindHistory {
    /// `FindInProjectSettingsBase.MAX_RECENT_SIZE`.
    const MAX_RECENT_SIZE: usize = 300;

    /// Gives the project at `root` the texts it had when it was last open.
    pub fn project_opened(root: &MachinePath, mut recents: Recents, cx: &mut App) {
        for texts in &mut recents {
            // `initializeComponent`: no duplicates.
            let mut seen = std::collections::HashSet::new();
            texts.retain(|text| seen.insert(text.clone()));
        }
        let projects = &mut cx.default_global::<Self>().projects;
        projects.retain(|(project, _)| project != root);
        projects.push((root.to_owned(), recents));
    }

    pub fn project_closed(root: &MachinePath, cx: &mut App) {
        let history = cx.default_global::<Self>();
        history.projects.retain(|(project, _)| project != root);
        history.shown.retain(|(_, project)| project != root);
    }

    /// From now on what is searched for in `window` belongs to the project at `root`.
    pub fn project_shown(window: gpui::WindowId, root: &MachinePath, cx: &mut App) {
        let shown = &mut cx.default_global::<Self>().shown;
        shown.retain(|(id, _)| *id != window);
        shown.push((window, root.to_owned()));
    }

    /// The place of the project that `window` shows, or of the first one open where it is no frame.
    fn place(&self, window: gpui::WindowId) -> usize {
        let root = self.shown.iter().find(|(id, _)| *id == window).map(|(_, root)| root);
        self.projects.iter().position(|(project, _)| Some(project) == root).unwrap_or(0)
    }

    /// The texts of the project that `window` shows, or of the first one open where it is no frame.
    pub fn recents(window: gpui::WindowId, cx: &App) -> Recents {
        let Some(history) = cx.try_global::<Self>() else { return Default::default() };
        history.projects.get(history.place(window)).map(|(_, recents)| recents.clone()).unwrap_or_default()
    }

    /// The texts of the project at `root`.
    pub fn recents_of(root: &MachinePath, cx: &App) -> Recents {
        let projects = cx.try_global::<Self>().map(|history| history.projects.as_slice()).unwrap_or_default();
        projects.iter().find(|(project, _)| project == root).map(|(_, recents)| recents.clone()).unwrap_or_default()
    }

    /// `addRecentStringToList`: an empty text counts too.
    pub fn remember(window: gpui::WindowId, index: usize, text: String, cx: &mut App) {
        let history = cx.default_global::<Self>();
        let place = history.place(window);
        if history.projects.is_empty() {
            history.projects.push(Default::default());
        }
        let items = &mut history.projects[place].1[index];
        items.retain(|s| s != &text);
        items.insert(0, text);
        items.truncate(Self::MAX_RECENT_SIZE);
    }

    /// `SearchTextArea.ShowHistoryAction`: the texts at `index` in a list under the field `area`
    /// (`Utils.showCompletionPopup`); the one chosen goes in `field`.
    #[allow(clippy::too_many_arguments)]
    pub fn show<V: 'static>(
        owner: &mut V,
        menu: fn(&mut V) -> &mut jolt_ui::popup_menu::ContextMenu,
        project: gpui::WindowId,
        index: usize,
        field: Entity<TextField>,
        area: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        /// How much wider than its field the list can be.
        const WIDER: f32 = 200.;
        /// `PopupChooserBuilder.myVisibleRowCount`.
        const VISIBLE_ROWS: usize = 15;
        /// `DefaultListCellRenderer`'s border, a pixel at each side: the list's width is taken
        /// before the popup gives it its own renderer.
        const RENDERER_BORDER: f32 = 2.;
        /// `AbstractPopup.defaultPointUnderneathOf`.
        const OFFSET_X: f32 = 2.;
        /// UIBundle `message.noMatchesFound`, which `ListWithFilter` gives a popup's list.
        const NO_MATCHES_FOUND: &str = "No matches found";
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
        let values = Self::recents(project, cx)[index].clone();
        // A line break draws nothing.
        let texts: Vec<_> = values.iter().map(|text| text.replace('\n', "")).collect();
        let theme = cx.theme();
        let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let widest =
            texts.iter().map(|text| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, size, window))).fold(0., f32::max);
        let style = ListStyle {
            width: Some((widest + RENDERER_BORDER).min(f32::from(area.size.width) + WIDER)),
            max_rows: Some(VISIBLE_ROWS),
            // `Utils.showCompletionPopup`'s `createListPopupBuilder`.
            chooser: true,
            background: Some(theme.color_or("List.background", 0x191A1C)),
            empty_text: Some(NO_MATCHES_FOUND),
            ..Default::default()
        };
        let entries = texts.into_iter().enumerate().map(|(i, text)| ListEntry::Item(ListItem::new(i.to_string(), text))).collect();
        jolt_ui::popup_menu::ContextMenu::show_list_styled(
            owner,
            menu,
            entries,
            area.bottom_left() + gpui::point(px(OFFSET_X), px(0.)),
            style,
            move |_, id, window, cx| {
                if let Ok(i) = id.parse::<usize>()
                    && let Some(value) = values.get(i)
                {
                    field.update(cx, |f, cx| {
                        f.set_text(value, cx);
                        f.move_to_end(cx);
                    });
                    TextField::focus(&field, window, cx);
                }
            },
            window,
            cx,
        );
    }
}

pub struct SearchBar {
    /// A banner is right above the bar (`EditorTopPanel` has a component).
    /// Between what is above the editor and the bar.
    room_above: Pixels,
    /// The widths of the fields' widest lines and the widest a field's viewport gets, as last laid out.
    text_widths: [f32; 2],
    text_cap: f32,
    /// The height the editor has made room for.
    shown_height: Pixels,
    history: jolt_ui::popup_menu::ContextMenu,
    /// The frame it is in, whose project's recent texts it adds to.
    project: gpui::WindowId,
    editor: WeakEntity<Editor>,
    search: Entity<TextField>,
    replace: Entity<TextField>,
    replace_mode: bool,
    options: SearchOptions,
    /// The search's error: a regular expression that does not compile.
    error: Option<String>,
    search_epoch: usize,
    /// `SearchTextArea.JUST_CLEARED_KEY`: the clear button emptied the search field.
    just_cleared: bool,
    /// Replace, Replace All and Exclude, which take the focus when pressed or tabbed to.
    replace_buttons: [FocusHandle; 3],
    /// Match Case, Words, Regex and Preserve Case, which only Tab gives the focus.
    option_buttons: [FocusHandle; 4],
    /// Where the filter button was last painted: its popup shows under it.
    filter_button: std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
    more_button: std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
    /// Where the fields were last painted: their histories show under them.
    areas: [std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>; 2],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchBarEvent> for SearchBar {}

impl SearchBar {
    pub fn new(
        editor: WeakEntity<Editor>,
        replace_mode: bool,
        text: &str,
        options: SearchOptions,
        project: gpui::WindowId,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            field.claim_keys(&["up", "down"]);
            field.set_text(text, cx);
            field
        });
        let replace = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            field.claim_keys(&["up", "down"]);
            field
        });
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Changed => {
                    this.highlight_all_matches(false, cx);
                    this.resized(cx);
                    this.schedule_search(cx)
                }
            }),
            cx.subscribe(&replace, |this, _, _: &TextFieldEvent, cx| {
                this.highlight_all_matches(false, cx);
                this.replace_text_changed(cx);
                this.resized(cx);
                cx.notify();
            }),
        ];
        let mut bar = Self {
            room_above: px(0.),
            history: Default::default(),
            shown_height: px(0.),
            text_widths: [0.; 2],
            text_cap: f32::MAX,
            project,
            editor,
            search,
            replace,
            replace_mode,
            options,
            error: None,
            search_epoch: 0,
            just_cleared: false,
            replace_buttons: std::array::from_fn(|_| cx.focus_handle()),
            option_buttons: std::array::from_fn(|_| cx.focus_handle()),
            filter_button: Default::default(),
            more_button: Default::default(),
            areas: Default::default(),
            _subscriptions: subscriptions,
        };
        bar.shown_height = bar.height(cx);
        bar
    }

    /// `EditorSearchSession.setMatchesLimit`.
    fn highlight_all_matches(&self, all: bool, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, _| editor.highlight_all_matches(all)).ok();
    }

    /// The bar's height: the wrapper's border around the search field, and the replace field in the replace mode.
    pub fn height(&self, cx: &App) -> Pixels {
        self.room_above + px(self.box_height(cx))
    }

    /// The height without the room above.
    fn box_height(&self, cx: &App) -> f32 {
        let replace = if self.replace_mode { self.row_height(1, cx) } else { 0. };
        TOP * 2. + self.row_height(0, cx) + replace
    }

    pub(crate) fn set_room_above(&mut self, room: Pixels, cx: &mut Context<Self>) {
        if self.room_above != room {
            self.room_above = room;
            self.resized(cx);
            cx.notify();
        }
    }

    /// A field's rows. Its viewport is as wide as the text, up to `text_cap` (from the last layout).
    fn rows(&self, index: usize, cx: &App) -> Rows {
        let theme = cx.theme();
        let field = if index == 0 { &self.search } else { &self.replace };
        let line = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32;
        Rows::new(field.read(cx), FIELD_STYLE, line, self.text_widths[index], self.text_cap, cx)
    }

    fn row_height(&self, index: usize, cx: &App) -> f32 {
        SearchTextArea::height_with_rows(field_frame(cx.theme()), FIELD_STYLE, self.rows(index, cx))
    }

    /// Has the editor make room for the bar's new height, once it is free.
    fn resized(&mut self, cx: &mut Context<Self>) {
        let bar = cx.weak_entity();
        cx.defer(move |cx| {
            bar.update(cx, |bar, cx| {
                let height = bar.height(cx);
                let delta = height - std::mem::replace(&mut bar.shown_height, height);
                if delta != px(0.) {
                    bar.editor.update(cx, |editor, cx| editor.header_resized(delta, cx)).ok();
                    cx.notify();
                }
            })
            .ok();
        });
    }

    pub(crate) fn shown_height(&self) -> Pixels {
        self.shown_height
    }

    /// `FindModel.isMultiline`: either field holds several lines.
    fn is_multiline(&self, cx: &App) -> bool {
        self.search.read(cx).line_count() > 1 || self.replace.read(cx).line_count() > 1
    }

    pub(crate) fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.search.read(cx).is_focused(window) || self.replace.read(cx).is_focused(window) || self.button_focused(window)
    }

    /// Whether one of the bar's buttons has the focus.
    fn button_focused(&self, window: &Window) -> bool {
        self.replace_buttons.iter().chain(&self.option_buttons).any(|button| button.is_focused(window))
    }

    /// `ReplaceAction`, `ReplaceAllAction` and `ExcludeAction`'s updates.
    fn replace_buttons_enabled(&self, cx: &App) -> [bool; 3] {
        let (current, count) = self.editor.upgrade().and_then(|editor| editor.read(cx).search_position()).unwrap_or_default();
        [count > 0, count > 0, current > 0]
    }

    /// The bar's focus cycle (`updateBindingsActionsAndFocus`): the fields, their options, then the enabled replace buttons.
    fn traverse_focus(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let fields = [(&self.search, true), (&self.replace, self.replace_mode)];
        let order = fields.iter().fold(FocusOrder::default(), |order, (field, shows)| order.then(field.focus_handle(cx), *shows));
        let options = self.option_buttons.iter().zip([true, true, true, self.replace_mode]);
        let order = options.fold(order, |order, (button, shows)| order.then(button.clone(), shows));
        let buttons = self.replace_buttons.iter().zip(self.replace_buttons_enabled(cx));
        let order = buttons.fold(order, |order, (button, enabled)| order.then(button.clone(), self.replace_mode && enabled));
        order.go(forward, window, cx);
        cx.notify();
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |field, cx| field.select_all(cx));
        TextField::focus(&self.search, window, cx);
    }

    /// `SwitchToFind`/`SwitchToReplace`: changes the mode and focuses the search field.
    pub fn set_mode(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.replace_mode != replace;
        self.replace_mode = replace;
        if changed {
            self.model_changed(cx);
        }
        self.replace_text_changed(cx);
        self.resized(cx);
        self.focus_search(window, cx);
        cx.notify();
    }

    /// The text and the options searched for.
    pub(crate) fn query(&self, cx: &App) -> (String, SearchOptions) {
        (self.search.read(cx).text().to_owned(), self.options)
    }

    /// The replacement (`FindModel.getStringToReplace`).
    pub(crate) fn replacement(&self, cx: &App) -> String {
        self.replace.read(cx).text().to_owned()
    }

    /// Find or Replace from the editor while the bar is open (`FindUtil.configureFindModel`): the editor has said
    /// whether to search in the selection. It searches once the editor is free.
    pub(crate) fn configure(&mut self, replace: bool, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_mode = replace;
        self.search.update(cx, |field, cx| field.set_text(&text, cx));
        self.replace_text_changed(cx);
        self.resized(cx);
        self.focus_search(window, cx);
        let bar = cx.entity();
        cx.defer(move |cx| bar.update(cx, |bar, cx| bar.model_changed(cx)));
        cx.notify();
    }

    fn in_selection(&self, cx: &App) -> bool {
        self.editor.upgrade().is_some_and(|editor| editor.read(cx).search_in_selection())
    }

    /// `ToggleFindInSelectionAction`.
    fn toggle_in_selection(&mut self, cx: &mut Context<Self>) {
        let on = !self.in_selection(cx);
        self.editor.update(cx, |editor, _| editor.set_search_in_selection(on)).ok();
        self.model_changed(cx);
    }

    /// `EditorSearchSession`'s model observer, after the mode or whether to search in the selection changed.
    fn model_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).text().to_owned();
        let in_selection = self.in_selection(cx);
        let new_text = self.editor.update(cx, |editor, cx| {
            if !in_selection {
                return text.is_empty().then(|| editor.selected_text()).flatten();
            }
            if text == editor.search_start_text() {
                return Some(String::new());
            }
            editor.restore_search_start(cx);
            None
        });
        if let Ok(Some(new_text)) = new_text
            && new_text != text
        {
            self.search.update(cx, |field, cx| field.set_text(&new_text, cx));
        }
        self.run_search(true, cx);
    }

    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search_epoch += 1;
        let epoch = self.search_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            this.update(cx, |this, cx| {
                if this.search_epoch == epoch {
                    this.run_search(true, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Searches the editor for the field's text; `select` selects and shows the current match.
    pub fn run_search(&mut self, select: bool, cx: &mut Context<Self>) {
        let text = self.search.read(cx).text().to_owned();
        let options = self.options;
        let select = select && scroll_to_results(cx);
        let result = self.editor.update(cx, |editor, cx| editor.set_search(&text, options, select, cx));
        // `nothingToSearchFor`.
        self.just_cleared &= text.is_empty();
        if select && (text.is_empty() || Search::is_vague(&text, options)) && !self.just_cleared {
            self.editor.update(cx, |editor, cx| editor.restore_search_start(cx)).ok();
        }
        self.error = match result {
            Ok(Err(error)) => Some(error),
            _ => None,
        };
        let settings = cx.default_global::<FindSettings>();
        settings.text = text.clone();
        settings.options = options;
        cx.set_global(FindNext::Search(crate::editor::find_next::FindModel::new(text, options)));
        cx.notify();
    }

    fn toggle_option(&mut self, option: OptionField, cx: &mut Context<Self>) {
        let value = option(&mut self.options);
        *value = !*value;
        self.run_search(true, cx);
    }

    /// `EditorSearchSession.createMoreGroup`.
    fn more_entries(&self, cx: &App) -> Vec<ListEntry> {
        let text = |bundle: &str, key: &str, cx: &App| ActionTexts::message(bundle, key, &[], cx).unwrap_or_default();
        let has_matches = self.has_matches(cx);
        let action = |id: &'static str, cx: &App| {
            let mut item = ListItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default());
            item.shortcut = ActionShortcuts::text(id, cx);
            item
        };
        // `FindAllAction`, with Find Usages' shortcut, in a file's editor.
        let mut find_all = ListItem::new(FIND_ALL, text("messages.IdeBundle", "show.in.find.window.button.name.newui", cx))
            .icon("expui/general/openInToolWindow.svg");
        find_all.shortcut = ActionShortcuts::text("FindUsages", cx);
        let find_all = find_all.enabled(has_matches && self.is_file_editor(cx));
        let mut entries = vec![
            ListEntry::Item(find_all),
            ListEntry::Header(text("messages.ApplicationBundle", "editorsearch.more.multiple.cursors", cx)),
        ];
        // `OccurrenceAction.update`: the first two not in the replace mode, nor on in a selection.
        if !self.replace_mode {
            let on = has_matches && !self.in_selection(cx);
            entries.push(ListEntry::Item(action(ADD_MATCH, cx).icon("expui/general/add.svg").enabled(on)));
            entries.push(ListEntry::Item(action(REMOVE_MATCH, cx).icon("expui/general/remove.svg").enabled(on)));
        }
        entries.push(ListEntry::Item(action(SELECT_ALL_MATCHES, cx).enabled(has_matches)));
        entries.push(ListEntry::Separator);
        let scroll = action(SCROLL_TO_RESULTS, cx);
        entries.push(ListEntry::Item(scroll.toggle(scroll_to_results(cx))));
        jolt_ui::list_popup::shown_icons(entries, cx)
    }

    fn show_more_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.more_entries(cx);
        let button = self.more_button.get();
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| this.more_action(&id, cx);
        ContextMenu::show_list(self, |this| &mut this.history, None, entries, position, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.history, |this, _, cx| this.more_entries(cx), window, cx);
    }

    fn has_matches(&self, cx: &App) -> bool {
        self.editor.upgrade().and_then(|editor| editor.read(cx).search_position()).is_some_and(|(_, count)| count > 0)
    }

    /// Whether the editor shows a file (`EditorContextManager.getPsiFileForEditor`), not a comparison.
    fn is_file_editor(&self, cx: &App) -> bool {
        self.editor.upgrade().is_some_and(|editor| editor.read(cx).kind() == crate::EditorKind::MainEditor)
    }

    /// The more popup's actions, which their shortcuts run too while the bar has the focus.
    fn more_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let on = self.has_matches(cx) && !self.replace_mode && !self.in_selection(cx);
        match id {
            ADD_MATCH if on => {
                self.editor.update(cx, |editor, cx| editor.add_next_match(cx)).ok();
            }
            REMOVE_MATCH if on => {
                self.editor.update(cx, |editor, cx| editor.remove_match(cx)).ok();
            }
            SELECT_ALL_MATCHES if self.has_matches(cx) => {
                let reveal = !scroll_to_results(cx);
                self.editor.update(cx, |editor, cx| editor.select_all_matches(reveal, cx)).ok();
                cx.emit(SearchBarEvent::Close);
            }
            FIND_ALL if self.has_matches(cx) && self.is_file_editor(cx) => {
                cx.emit(SearchBarEvent::FindAll(self.search.read(cx).text().to_owned(), self.options));
            }
            SCROLL_TO_RESULTS => {
                let settings = cx.default_global::<FindSettings>();
                settings.scroll_to_results = !settings.scroll_to_results;
            }
            _ => {}
        }
        cx.notify();
    }

    /// `ShowFilterPopupGroup`: the search contexts, under their caption.
    fn filter_entries(&self, cx: &App) -> Vec<ListEntry> {
        let caption = ActionTexts::message("messages.ActionsBundle", "separator.ShowFilterPopup.searchScope", &[], cx).unwrap_or_default();
        let mut in_selection = ListItem::new(IN_SELECTION, find_message("find.selection.only", cx));
        // `ToggleFindInSelectionAction.getShortcut`.
        in_selection.shortcut = ActionShortcuts::text(if self.replace_mode { "Replace" } else { IN_SELECTION }, cx).map(Into::into);
        let in_selection = in_selection.toggle(self.in_selection(cx));
        let mut entries = vec![ListEntry::Item(in_selection), ListEntry::Header(caption)];
        entries.extend(crate::search_context::entries(self.options.context, cx));
        entries
    }

    fn show_filter_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.filter_entries(cx);
        // `AbstractPopup.defaultPointUnderneathOf`, for an `ActionButton`.
        let button = self.filter_button.get();
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if id == IN_SELECTION {
                this.toggle_in_selection(cx);
            } else if let Some(context) = crate::search_context::from_entry(&id) {
                this.options.context = context;
                this.run_search(true, cx);
            }
        };
        ContextMenu::show_list(self, |this| &mut this.history, None, entries, position, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.history, |this, _, cx| this.filter_entries(cx), window, cx);
    }

    fn show_history(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let field = if index == 0 { self.search.clone() } else { self.replace.clone() };
        let area = self.areas[index].get();
        FindHistory::show(self, |this| &mut this.history, self.project, index, field, area, window, cx);
    }

    /// `EditorSearchSession.setTextInField`.
    pub(crate) fn set_text(&self, text: &str, cx: &mut Context<Self>) {
        self.search.update(cx, |field, cx| field.set_text(text, cx));
    }

    /// Looks for `text` too, as a regular expression or not (`HighlightUsagesHandler.doRangeHighlighting`).
    pub(crate) fn set_query(&mut self, text: &str, regex: bool, cx: &mut Context<Self>) {
        self.options.regex = regex;
        self.set_text(text, cx);
        cx.notify();
    }

    pub(crate) fn remember(&self, cx: &mut App) {
        FindHistory::remember(self.project, 0, self.search.read(cx).text().to_owned(), cx);
        if self.replace_mode {
            FindHistory::remember(self.project, 1, self.replace.read(cx).text().to_owned(), cx);
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.remember(cx);
        self.editor.update(cx, |editor, cx| editor.search_step(forward, cx)).ok();
        cx.notify();
    }

    /// The editor shows what the current match would be replaced by. Later, as the editor itself
    /// may be opening the bar.
    pub(crate) fn replace_text_changed(&self, cx: &mut Context<Self>) {
        let text = self.replace_mode.then(|| self.replace.read(cx).text().to_owned());
        let editor = self.editor.clone();
        cx.defer(move |cx| {
            editor.update(cx, |editor, cx| editor.set_replace_text(text, cx)).ok();
        });
    }

    fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_with(Editor::replace_current, window, cx);
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_with(Editor::replace_all, window, cx);
    }

    /// Replaces matches once the file can be written (`FindUtil.replace`).
    fn replace_with(
        &mut self,
        replace: fn(&mut Editor, &str, &mut Context<Editor>) -> Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, bar) = (self.replace.read(cx).text().to_owned(), cx.weak_entity());
        let change = move |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            let result = replace(editor, &text, cx);
            window.defer(cx, move |window, cx| {
                if let Err(message) = result {
                    crate::replacement::show_error(crate::replacement::ERROR_TITLE, message, window, cx);
                }
                bar.update(cx, |_, cx| cx.notify()).ok();
            });
        };
        let replaced = |editor: &mut Editor, cx: &mut Context<Editor>| {
            if editor.has_matches() { editor.change_with_access(change, window, cx) } else { change(editor, window, cx) }
        };
        self.editor.update(cx, replaced).ok();
    }

    fn exclude(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.toggle_exclude_current(cx)).ok();
        cx.notify();
    }

    /// The bar's own actions while one of its fields has focus; the rest go on to the window.
    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let in_replace = self.replace.read(cx).is_focused(window);
        match action.id.as_ref() {
            // `SearchTextArea.getNewLineKeystroke`: Shift with Command or Control, and Enter.
            "EditorCompleteStatement" => {
                let field = if in_replace { &self.replace } else { &self.search };
                field.update(cx, |field, cx| field.insert_break(cx));
            }
            // Command or Control with Enter in the search field: to the editor, or closing the bar when empty.
            "EditorSplitLine" if !in_replace => {
                if self.search.read(cx).text().is_empty() {
                    cx.emit(SearchBarEvent::Close);
                } else {
                    self.remember(cx);
                    self.editor.update(cx, |editor, cx| window.focus(&gpui::Focusable::focus_handle(editor, cx), cx)).ok();
                }
            }
            // `PrevNextOccurrenceAction.getSingleLineShortcuts`: these step only with a line in each field.
            "EditorEnter" if !in_replace && self.is_multiline(cx) => {}
            "EditorStartNewLine" | "EditorUp" | "EditorDown" if self.is_multiline(cx) => {}
            // `SearchReplaceComponent`: Enter replaces in the replace field.
            "EditorEnter" if in_replace => self.replace_current(window, cx),
            // `NextOccurrenceAction`/`PrevOccurrenceAction`: Enter and Down, Shift+Enter and Up.
            "EditorEnter" | "EditorDown" | "FindNext" => self.step(true, cx),
            "EditorStartNewLine" | "EditorUp" | "FindPrevious" => self.step(false, cx),
            IN_SELECTION => self.toggle_in_selection(cx),
            "EditorEscape" => cx.emit(SearchBarEvent::Close),
            SHOW_HISTORY if in_replace || self.search.read(cx).is_focused(window) => self.show_history(in_replace.into(), window, cx),
            SHOW_FILTER_POPUP => self.show_filter_popup(window, cx),
            // In the replace mode Replace's shortcut is Search In Selection's.
            "Replace" if self.replace_mode => self.toggle_in_selection(cx),
            id @ (ADD_MATCH | REMOVE_MATCH | SELECT_ALL_MATCHES) => self.more_action(id, cx),
            "FindUsages" => self.more_action(FIND_ALL, cx),
            // `CommonShortcuts.ALT_ENTER`.
            "ShowIntentionActions" => self.more_action(SELECT_ALL_MATCHES, cx),
            "Find" => self.set_mode(false, window, cx),
            "Replace" => self.set_mode(true, window, cx),
            "EditorTab" => self.traverse_focus(true, window, cx),
            "EditorUnindentSelection" => self.traverse_focus(false, window, cx),
            _ => cx.propagate(),
        }
    }

    /// `EditorSearchSession.getEmptyText`: what the empty search field says.
    fn empty_text(&self, cx: &App) -> String {
        let message = |key: &str, args: &[&str]| {
            ActionTexts::message("messages.ApplicationBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
        };
        if self.in_selection(cx) {
            let selected = self.editor.upgrade().and_then(|editor| editor.read(cx).selected_text());
            let shortcut = ActionShortcuts::text(if self.replace_mode { "Replace" } else { IN_SELECTION }, cx);
            return match shortcut {
                Some(shortcut) if selected.is_some_and(|text| text.contains('\n')) => {
                    message("editorsearch.in.selection.with.hint", &[shortcut.as_ref()])
                }
                _ => message("editorsearch.in.selection", &[]),
            };
        }
        let options = [
            (self.options.case_sensitive, "find.case.sensitive"),
            (self.options.whole_words, "find.whole.words"),
            (self.options.regex, "find.regex"),
        ];
        let chosen: Vec<String> =
            options.iter().filter(|(on, _)| *on).map(|(_, key)| find_message(key, cx).replace('&', "").to_lowercase()).collect();
        let text = match chosen.as_slice() {
            [] => return message("editorsearch.search.hint", &[]),
            [one] => one.clone(),
            [first, second, ..] => format!("{first} and {second}"),
        };
        // `StringUtil.capitalize`.
        let mut letters = text.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }

    /// `EditorSearchSession.updateResults`: the result count and whether it is an error.
    fn status(&self, cx: &App) -> (String, bool) {
        if self.search.read(cx).text().is_empty() {
            return ("0 results".into(), false);
        }
        if self.error.is_some() {
            return ("Bad pattern".into(), true);
        }
        if Search::is_vague(self.search.read(cx).text(), self.options) {
            return (
                ActionTexts::message("messages.ApplicationBundle", "editorsearch.empty.string.matches", &[], cx)
                    .unwrap_or_default()
                    .to_string(),
                false,
            );
        }
        match self.editor.upgrade().and_then(|editor| editor.read(cx).search_position()) {
            // `editorsearch.noselection`.
            Some((_, 0)) if self.in_selection(cx) && self.editor.upgrade().is_some_and(|editor| !editor.read(cx).has_selection()) => {
                ("No selection".into(), false)
            }
            Some((_, 0)) | None => ("0 results".into(), true),
            Some(_) if self.too_many_matches(cx) => (format!("{}+", format_int(MATCHES_LIMIT)), false),
            Some((0, 1)) => ("1 result".into(), false),
            Some((0, total)) => (format!("{} results", format_int(total)), false),
            Some((current, total)) => (format!("{}/{}", format_int(current), format_int(total)), false),
        }
    }

    fn too_many_matches(&self, cx: &App) -> bool {
        self.editor.upgrade().is_some_and(|editor| editor.read(cx).too_many_matches())
    }
}

fn scroll_to_results(cx: &App) -> bool {
    cx.try_global::<FindSettings>().is_none_or(|settings| settings.scroll_to_results)
}

/// The bar's key context, and its fields' in it, whose own keys (Next Word's ⌃⌥F) come after the bar's.
pub const KEY_CONTEXT: &str = "SearchReplace";
pub const FIELD_KEY_CONTEXT: &str = "SearchReplace > Editor";
/// The keymap actions whose shortcuts its toolbar registers on it.
pub const ACTIONS: [&str; 7] =
    [SHOW_HISTORY, SHOW_FILTER_POPUP, IN_SELECTION, ADD_MATCH, REMOVE_MATCH, SELECT_ALL_MATCHES, "ShowIntentionActions"];
const ADD_MATCH: &str = "SelectNextOccurrence";
const REMOVE_MATCH: &str = "UnselectPreviousOccurrence";
const SELECT_ALL_MATCHES: &str = "SelectAllOccurrences";
const SCROLL_TO_RESULTS: &str = "ToggleScrollToResultsDuringTypingAction";
const SHOW_HISTORY: &str = "ShowSearchHistory";
const SHOW_FILTER_POPUP: &str = "ShowFilterPopup";
/// `ToggleFindInSelectionAction`'s id.
const IN_SELECTION: &str = "ToggleFindInSelection";

/// One of the search options, as a toggle sets it.
type OptionField = fn(&mut SearchOptions) -> &mut bool;

/// The colors of the bar, from the theme.
pub(crate) struct Colors {
    pub background: Hsla,
    pub box_fill: Hsla,
    pub box_border: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub live: Hsla,
    pub status: Hsla,
    pub status_error: Hsla,
    pub text: Hsla,
    pub text_error: Hsla,
    pub placeholder: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    pub button_border: Hsla,
    pub button_disabled_border: Hsla,
    pub button_focused_border: Hsla,
    pub button_arc: f32,
    pub focus: Hsla,
    pub button_disabled_text: Hsla,
    pub button_text: Hsla,
}

impl Colors {
    pub fn new(theme: &Theme) -> Self {
        Self {
            background: theme.color_or("EditorTabs.background", 0x191A1C),
            box_fill: theme.color_or("Editor.SearchField.background", 0x212326),
            box_border: theme.color_or("Editor.SearchField.borderColor", 0x26282C),
            hover: theme.color_or("ActionButton.hoverBackground", 0x393B40),
            pressed: theme.color_or("ActionButton.pressedBackground", 0x43454A),
            live: jolt_ui::live_indicator(theme),
            status: theme.color_or("Label.infoForeground", 0x6F737A),
            status_error: theme.color_or("Label.errorForeground", 0xF57E84),
            text: theme.color_or("TextField.foreground", 0xD1D3D9),
            text_error: theme.color_or("SearchField.errorForeground", 0xF57E84),
            placeholder: theme.color_or("Component.infoForeground", 0x6F737A),
            selection: theme.color_or("TextField.selectionBackground", 0x2A4371),
            caret: theme.color_or("TextField.caretForeground", 0xBBBBBB),
            button_border: theme.color_or("Button.startBorderColor", 0x40434A),
            button_disabled_border: theme.color_or("Button.disabledBorderColor", 0x33353B),
            // `JBUI.CurrentTheme.Button.focusBorderColor`, `DarculaUIUtil.Outline.focus`.
            button_focused_border: theme.color_or("Button.focusedBorderColor", 0x87AFDA),
            button_arc: theme.int("Button.arc", 6) as f32,
            focus: theme.color_or("Component.focusColor", 0x3871E1),
            button_disabled_text: theme.color_or("Button.disabledText", 0x4C4F56),
            // `ActionToolbarImpl.tweakActionComponentUI`: `ColorUtil.dimmer(JBColor.BLACK)`.
            button_text: dimmer(theme.color_or("Label.foreground", 0xD1D3D9)),
        }
    }
}

/// `ColorUtil.dimmer`: each channel 80% of the way from white, as `java.awt.Color` rounds floats.
fn dimmer(color: Hsla) -> Hsla {
    let rgb = color.to_rgb();
    let channel = |value: f32| ((value * 0.8 + 0.2) * 255. + 0.5).floor() / 255.;
    gpui::Rgba { r: channel(rgb.r), g: channel(rgb.g), b: channel(rgb.b), a: 1. }.into()
}

/// The width of `text` in the UI font at `size`, as IntelliJ's integer metrics measure it.
pub(crate) fn text_width(text: &str, size: Pixels, window: &Window, cx: &App) -> f32 {
    let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
    f32::from(java_string_width(text, &font, size, window))
}

/// `Splitter.computeFirstComponentSize` with minimum and preferred sizes honored, giving way to
/// the second component's when short of room (`HONOR_THE_SECOND_MIN_SIZE`).
pub(crate) fn first_size(total: f32, first: f32, second: f32) -> f32 {
    let size1 = PROPORTION * total;
    let size2 = total - size1;
    if total < first + second {
        total - second
    } else if size1 < first {
        first
    } else if size2 < second {
        total - second
    } else {
        size1
    }
}

/// `SwingUtilities.layoutCompoundLabel` centering: the view's middle less half the text, each
/// halved as an int, so a 41 pixel text in a 72 pixel view starts at 36 - 20 = 16.
pub(crate) fn swing_center(view_x: f32, view_width: f32, text_width: f32) -> f32 {
    view_x + ((view_width as i32) / 2 - (text_width as i32) / 2) as f32
}

/// An absolutely placed box.
pub(crate) fn placed(x: f32, y: f32, width: f32, height: f32) -> gpui::Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
}

impl Render for SearchBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = Colors::new(theme);
        let (frame, insets) = (field_frame(theme), toolbar_insets(theme));
        let ui_size = theme.ui_font_size;
        // `ActionToolbarImpl.tweakActionComponentUI`.
        let small_size = small_size(theme);
        let family = theme.ui_font_family.clone();
        let width = self.editor.upgrade().map_or(px(800.), |editor| editor.read(cx).view_width());
        let width = f32::from(width);

        let search_text = self.search.read(cx).text().to_owned();
        let replace_text = self.replace.read(cx).text().to_owned();
        let (status, status_error) = self.status(cx);
        let not_found = status_error;

        // The toolbars' preferred widths: the status label sized for "9888 results" in the
        // label font, four buttons and the close button inside its insets; the replace buttons.
        let label_width = status_width(window, cx);
        // Past the match limit, the link that highlights them all: `ActionLink` in the toolbar's small font, a pixel for
        // its focus frame on either side.
        let highlight_all = self.too_many_matches(cx).then(|| find_message("link.click.to.highlight", cx));
        let link_width = highlight_all.as_ref().map_or(0., |text| text_width(text, small_size, window, cx) + 2.);
        let find_toolbar = insets.left + label_width + 26. * 5. + link_width + insets.right;
        let button_width = |text: &str| (text_width(text, small_size, window, cx) + 30.).max(74.);
        let buttons_enabled = self.replace_buttons_enabled(cx);
        let has_matches = buttons_enabled[0];
        let excluded = self.editor.upgrade().is_some_and(|editor| editor.read(cx).current_excluded());
        // `ButtonAction`'s mnemonics.
        let replace_buttons = ["Re\u{1B}place", "Replace \u{1B}All", if excluded { "Inc\u{1B}lude" } else { "Exc\u{1B}lude" }];
        let replace_buttons = replace_buttons.map(|text| {
            let (text, mnemonic) = jolt_ui::mnemonic::split(text.into());
            let width = button_width(&text);
            (text, mnemonic, width)
        });
        let replace_toolbar: f32 = replace_buttons.iter().map(|(.., width)| width).sum();
        let right_pref = 6. + if self.replace_mode { find_toolbar.max(replace_toolbar) } else { find_toolbar };

        // The fields (`SearchTextArea`), their text 12 columns of "m" growing with the text up
        // to the room left.
        let splitter = width - 2. * SIDE - MODE_PANEL;
        let cap = (splitter - right_pref - 1. - ALL_ICONS).max(MIN_TEXT);
        let columns = 12. * text_width("m", ui_size, window, cx);
        // `JBTextArea.getPreferredSize`: the widest line.
        let widest = |text: &str| text.split('\n').map(|line| text_width(line, ui_size, window, cx)).fold(0., f32::max);
        let text_widths = [widest(&search_text), widest(&replace_text)];
        (self.text_widths, self.text_cap) = (text_widths, cap);
        self.resized(cx);
        let height = self.box_height(cx);
        let room_above = self.room_above;
        let rows = [self.rows(0, cx), self.rows(1, cx)];
        let row_heights = [self.row_height(0, cx), self.row_height(1, cx)];
        let text_box = |index: usize| columns.max(text_widths[index]).min(cap) + rows[index].bar_width();
        let field_pref = |index: usize, text: &str, extras| {
            SearchTextArea::preferred_width(frame, FIELD_STYLE, text_box(index), !text.is_empty(), extras)
        };
        let search_pref = field_pref(0, &search_text, 3);
        let replace_pref = field_pref(1, &replace_text, 1);
        let left_pref = if self.replace_mode { search_pref.max(replace_pref) } else { search_pref };
        // `Splitter.doLayout`: the first size is never negative; the right side, 6 pixels in,
        // takes the rest.
        let field_width = first_size(splitter - 1., left_pref, right_pref).round().max(0.);
        let fx = SIDE + MODE_PANEL;
        let toolbar_x = fx + field_width + 1. + 6.;
        let toolbar_width = (splitter - field_width - 1. - 6.).max(0.);

        let field_style = |error: bool| TextFieldStyle {
            font: jolt_ui::fonts::ui_font(&family),
            font_size: ui_size,
            color: if error { colors.text_error } else { colors.text },
            placeholder_color: colors.placeholder,
            selection: colors.selection,
            caret: colors.caret,
            top_aligned: true,
            placeholder: jolt_ui::text_field::PlaceholderShows::Focused,
        };
        let empty_text = self.empty_text(cx);
        self.search.update(cx, |field, _| {
            field.set_style(field_style(not_found));
            field.set_placeholder(empty_text);
        });
        self.replace.update(cx, |field, _| {
            field.set_style(field_style(false));
            field.set_placeholder("Replace");
        });

        let mut bar = div()
            .id("search-bar")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::perform))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let plain = !modifiers.control && !modifiers.alt && !modifiers.platform && !modifiers.function;
                if event.keystroke.key == "tab" && plain && this.button_focused(window) {
                    this.traverse_focus(!modifiers.shift, window, cx);
                    cx.stop_propagation();
                }
            }))
            .relative()
            .flex_none()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .bg(colors.background)
            // The Islands box (`SearchReplaceWrapper.paintComponent`): filled with arc 12 plus
            // the stroke, then a one pixel outline.
            .child(placed(6., 0., width - 12., height).rounded(px(7.)).bg(colors.box_fill))
            .child(placed(6., 0., width - 12., height).rounded(px(6.5)).border_1().border_color(colors.box_border));

        // The mode toggle: a chevron, right in find mode and down in replace mode.
        let mode_icon = if self.replace_mode { "expui/general/chevronDown.svg" } else { "expui/general/chevronRight.svg" };
        // `SearchReplaceComponent`'s mode action: switching to replace (Replace's shortcut) or back to
        // find (Find's).
        let mode_help = HelpTooltip::new(find_message(
            if self.replace_mode { "find.tooltip.switch.to.find" } else { "find.tooltip.switch.to.replace" },
            cx,
        ))
        .shortcut(ActionShortcuts::text(if self.replace_mode { "Find" } else { "Replace" }, cx));
        let mode_button = mode_help.install_on(toolbar_button("mode", 12., 10., mode_icon, true, None, &colors), "mode", window, cx);
        bar = bar.child(mode_button.on_click(cx.listener(|this, _, window, cx| {
            let replace = !this.replace_mode;
            this.set_mode(replace, window, cx);
        })));

        // The fields (`SearchTextArea`), each clipped to its bounds as Swing clips a component's
        // painting.
        let places: &[(usize, f32)] = if self.replace_mode { &[(0, TOP), (1, TOP + row_heights[0])] } else { &[(0, TOP)] };
        for &(index, fy) in places {
            let (field, text) = if index == 0 { (&self.search, &search_text) } else { (&self.replace, &replace_text) };
            let field_button = |id: &'static str, icon: &'static str| SearchTextArea::button(ActionButton::new((id, index), icon));
            let history = field_button("history", "expui/inline/searchHistory.svg")
                .help(search_text_area::history_tooltip(index == 0, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.show_history(index, window, cx)));
            let clear = (!text.is_empty()).then(|| {
                let clear_field = field.clone();
                SearchTextArea::clear_button(("clear", index), field.clone()).on_click(cx.listener(move |this, _, _, cx| {
                    this.just_cleared |= index == 0;
                    clear_field.update(cx, |field, cx| field.set_text("", cx));
                }))
            });
            let break_field = field.clone();
            let new_line = field_button("new-line", "expui/inline/newLine.svg")
                .help(search_text_area::new_line_tooltip(cx))
                .on_click(move |_, _, cx| break_field.update(cx, |field, cx| field.insert_break(cx)));
            let mut area = SearchTextArea::new(
                SharedString::from(format!("search-field-{index}")),
                field.clone(),
                frame,
                FIELD_STYLE,
                history,
                new_line,
            )
            .rows(rows[index])
            .place(self.areas[index].clone())
            .clear(clear);
            if index == 0 {
                // `ToggleMatchCase` (FindBundle's `find.case.sensitive`, not the popup's
                // `find.popup.case.sensitive`), `ToggleWholeWordsOnlyAction` and `ToggleRegex`.
                let toggles: [(&str, &str, &str, OptionField); 3] = [
                    ("match-case", "expui/inline/matchCase.svg", "find.case.sensitive", |o| &mut o.case_sensitive),
                    ("words", "expui/inline/exactWords.svg", "find.whole.words", |o| &mut o.whole_words),
                    ("regex", "expui/inline/regex.svg", "find.regex", |o| &mut o.regex),
                ];
                for ((id, path, key, option), focus) in toggles.into_iter().zip(&self.option_buttons) {
                    let selected = *option(&mut self.options.clone());
                    let button = SearchTextArea::option_button(id, path, key, selected, focus, cx);
                    area = area.extra(button.on_click(cx.listener(move |this, _, _, cx| this.toggle_option(option, cx))));
                }
            } else {
                let button = SearchTextArea::option_button(
                    "preserve-case",
                    "expui/inline/preserveCase.svg",
                    "find.options.replace.preserve.case",
                    self.options.preserve_case,
                    &self.option_buttons[3],
                    cx,
                );
                area = area.extra(button.on_click(cx.listener(|this, _, _, cx| this.toggle_option(|o| &mut o.preserve_case, cx))));
            }
            // A press on the field outside its buttons puts the caret in it.
            let focus_field = field.clone();
            bar = bar.child(
                placed(fx, fy, field_width, row_heights[index])
                    .overflow_hidden()
                    .id(("field-box", index))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| TextField::focus(&focus_field, window, cx))
                    .child(area),
            );
        }

        // The find toolbar: the status label, then previous, next, filter and more, and close at
        // the right.
        // The right side, clipped: its toolbars start at its left; close keeps to its right end
        // (`RightActionsAdjusterStrategyWrapper`).
        let mut right = placed(toolbar_x, TOP, toolbar_width, height - 2. * TOP).overflow_hidden();
        let metrics = FontMetrics::new(&family, small_size, FontWeight::NORMAL, cx);
        let label_x = insets.left;
        // Items that would reach the close button are left out.
        let room = toolbar_width - insets.right - 26.;
        if label_x + label_width <= room {
            let color = if status_error { colors.status_error } else { colors.status };
            right = right.child(status_label(status, color, (label_x, insets.top), label_width, window, cx));
        }
        let mut x = label_x + label_width;
        for forward in [false, true] {
            if x + 26. <= room {
                let mut button = occurrence_button(forward, (x, insets.top), has_matches, &colors, window, cx);
                if has_matches {
                    button = button.on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)));
                }
                right = right.child(button);
                x += 26.;
            }
        }
        for (id, path) in [("filter", "expui/general/filter.svg"), ("more", "expui/general/moreVertical.svg")] {
            if x + 26. > room {
                break;
            }
            // `ShowFilterPopupGroup`, and the more group (`EditorSearchSession`).
            let filter = id == "filter";
            let help = if filter {
                HelpTooltip::for_action(SHOW_FILTER_POPUP, None, cx)
            } else {
                HelpTooltip::new(ActionTexts::message("messages.ApplicationBundle", "editorsearch.more.popup", &[], cx).unwrap_or_default())
            };
            // `ShowFilterPopupGroup.enableLiveIndicator`.
            let badge = (filter && (self.options.context != SearchContext::Any || self.in_selection(cx))).then_some(colors.live);
            let bounds = if filter { self.filter_button.clone() } else { self.more_button.clone() };
            let button = help
                .install_on(toolbar_button(id, x, insets.top, path, true, badge, &colors), id, window, cx)
                .on_click(cx.listener(
                    move |this, _, window, cx| {
                        if filter { this.show_filter_popup(window, cx) } else { this.show_more_popup(window, cx) }
                    },
                ))
                .child(gpui::canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            right = right.child(button);
            x += 26.;
        }
        if let Some(text) = highlight_all
            && x + link_width <= room
        {
            // Centered in the toolbar's row of buttons, as high as its font.
            let y = insets.top + ((24 - metrics.height as i32) / 2) as f32;
            // `ActionToolbarImpl.tweakActionComponentUI`.
            let link = LinkLabel::new("highlight-all", text).font_size(small_size).color(colors.button_text).on_click(cx.listener(
                |this, _, _, cx| {
                    this.highlight_all_matches(true, cx);
                    this.run_search(true, cx);
                },
            ));
            right = right.child(div().absolute().left(px(x + 1.)).top(px(y)).child(link));
        }
        let close = close_button(room, insets.top, &colors, window, cx);
        right = right.child(close.on_click(cx.listener(|_, _, _, cx| cx.emit(SearchBarEvent::Close))));

        // The replace buttons (`FindReplaceActionButton`): outlined, with the toolbar's small
        // dimmed text.
        if self.replace_mode {
            let mut x = 0.;
            // Below the find toolbar, however many rows the fields have.
            let y = insets.top + jolt_ui::action_toolbar::BUTTON_HEIGHT + insets.bottom + REPLACE_TOOLBAR_Y;
            for (index, (text, mnemonic, button_width)) in replace_buttons.into_iter().enumerate() {
                let text_w = text_width(&text, small_size, window, cx);
                let text_x = swing_center(1., button_width - 2., text_w);
                let baseline = metrics.label_baseline(0, 30);
                let enabled = buttons_enabled[index];
                let handle = &self.replace_buttons[index];
                let focused = handle.is_focused(window) && window.is_window_active();
                let border = match enabled {
                    true if focused => colors.button_focused_border,
                    true => colors.button_border,
                    false => colors.button_disabled_border,
                };
                let id = gpui::ElementId::from(("replace-button", index));
                let button = placed(x, y, button_width, 30.).id(id.clone());
                let this = cx.weak_entity();
                let press = move |window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| match index {
                        0 => this.replace_current(window, cx),
                        1 => this.replace_all(window, cx),
                        _ => this.exclude(cx),
                    })
                    .ok();
                };
                let press: Option<jolt_ui::mnemonic::Press> = enabled.then(|| std::rc::Rc::new(press) as _);
                let text_color = if enabled { colors.button_text } else { colors.button_disabled_text };
                let look = (&jolt_ui::fonts::ui_font(&family), small_size, text_color);
                let underline = mnemonic.filter(|_| enabled);
                let underline =
                    underline.and_then(|letter| jolt_ui::mnemonic::button_line(&text, letter, (text_x, baseline as f32), look, window, cx));
                let button = jolt_ui::mnemonic::install(button, &id, (&text, mnemonic), Some(handle), press.clone(), window, cx);
                // A disabled one keeps the focus it has, but takes none.
                let button = if enabled {
                    jolt_ui::button::with_focus(button, handle.clone(), None)
                } else {
                    button.track_focus(handle).on_mouse_down(MouseButton::Left, keep_focus)
                };
                let button = button
                    // `DarculaButtonPainter.paintBorder`: the focus ring, then the outline.
                    .children(focused.then(|| {
                        let (color, arc) = (colors.focus, colors.button_arc);
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                use jolt_ui::darcula;
                                let (x, y) = (f32::from(bounds.origin.x) + 1., f32::from(bounds.origin.y) + 1.);
                                let ring = darcula::do_paint(x, y, button_width - 2., 28., arc, darcula::BW);
                                jolt_ui::java2d::fill_even_odd(&ring, color, bounds, window, cx);
                            },
                        )
                        .absolute()
                        .size_full()
                    }))
                    .child(placed(3., 3., button_width - 6., 24.).rounded(px(colors.button_arc / 2.)).border_1().border_color(border))
                    .child(
                        div()
                            .absolute()
                            .left(px(text_x))
                            .top(metrics.top_for_baseline(baseline))
                            .h(metrics.line_height())
                            .line_height(metrics.line_height())
                            .font(jolt_ui::fonts::ui_font(&family))
                            .text_size(small_size)
                            .text_color(text_color)
                            .whitespace_nowrap()
                            .child(text),
                    )
                    .children(underline)
                    .when_some(press, |button, press| button.on_click(move |_, window, cx| press(window, cx)));
                right = right.child(button);
                x += button_width;
            }
        }
        bar = bar.child(right).children(self.history.render(window));
        div().flex_none().w_full().pt(room_above).bg(colors.background).child(bar)
    }
}

/// The bar's buttons are not focusable (`setFocusable(false)`): pressing one leaves the focus in
/// the field.
fn keep_focus(_: &gpui::MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

/// A toolbar button (`ActionButton` in an `ActionToolbarImpl`): 26x24 with insets (1, 2, 1, 2),
/// whose hover look (`IdeaActionButtonLook`) is a rounded rectangle inside the insets.
pub(crate) fn toolbar_button(
    id: impl Into<gpui::ElementId>,
    x: f32,
    y: f32,
    path: &'static str,
    enabled: bool,
    badge: Option<Hsla>,
    colors: &Colors,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let group: SharedString = format!("toolbar-button-{id}").into();
    let (hover, pressed) = (colors.hover, colors.pressed);
    let mut look = placed(2., 1., 22., 22.).rounded(px(colors.button_arc / 2.)).id("look");
    if enabled {
        look = look.group_hover(group.clone(), move |style| style.bg(hover)).group_active(group.clone(), move |style| style.bg(pressed));
    }
    placed(x, y, 26., 24.)
        .id(id)
        .group(group)
        .on_mouse_down(MouseButton::Left, keep_focus)
        .child(look)
        // Centered; a badge makes the icon larger.
        .child(div().size_full().flex().items_center().justify_center().child(match badge {
            Some(color) => icon(path).badge(color),
            None => icon(path).disabled(!enabled),
        }))
}

/// `StatusTextAction`'s `JLabel`, as high as a toolbar button. Its width doesn't depend on its text (`status_width`).
pub(crate) fn status_label(text: String, color: Hsla, at: (f32, f32), width: f32, window: &Window, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    // `ActionToolbarImpl.tweakActionComponentUI`.
    let size = small_size(theme);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    div()
        .absolute()
        .left(px(at.0 + swing_center(0., width, text_width(&text, size, window, cx))))
        .top(px(at.1 + 1.) + metrics.top_for_baseline(metrics.label_baseline(0, 22)))
        .h(metrics.line_height())
        .line_height(metrics.line_height())
        .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
        .text_size(size)
        .text_color(color)
        .whitespace_nowrap()
        .child(text)
}

/// `StatusTextAction.createCustomComponent`: the room for "9888 results" in the label font.
pub(crate) fn status_width(window: &Window, cx: &App) -> f32 {
    text_width("9888 results", cx.theme().ui_font_size, window, cx)
}

/// The font size of texts in a toolbar.
fn small_size(theme: &Theme) -> Pixels {
    jolt_ui::fonts::relative_size(theme.ui_font_size, theme.int("Toolbar.Component.fontSizeOffset", -2) as i32)
}

/// `SearchReplaceComponent.CloseAction`: Escape's shortcuts.
pub(crate) fn close_button(x: f32, y: f32, colors: &Colors, window: &mut Window, cx: &mut App) -> gpui::Stateful<gpui::Div> {
    let help = HelpTooltip::new(find_message("find.close.button.name", cx)).shortcut(ActionShortcuts::text("EditorEscape", cx));
    help.install_on(toolbar_button("close", x, y, "expui/general/close.svg", true, None, colors), "close", window, cx)
}

/// `PrevOccurrenceAction` and `NextOccurrenceAction`, with the shortcuts of Find Previous and Find Next.
pub(crate) fn occurrence_button(
    forward: bool,
    at: (f32, f32),
    enabled: bool,
    colors: &Colors,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let (id, path, action, shortcut) = if forward {
        ("next", "expui/general/down.svg", "NextOccurence", "FindNext")
    } else {
        ("previous", "expui/general/up.svg", "PreviousOccurence", "FindPrevious")
    };
    let help = HelpTooltip::for_action(action, None, cx).shortcut(ActionShortcuts::text(shortcut, cx));
    help.install_on(toolbar_button(id, at.0, at.1, path, enabled, None, colors), id, window, cx)
}

/// A message of FindBundle.
pub(crate) fn find_message(key: &str, cx: &App) -> String {
    ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default().to_string()
}

#[cfg(test)]
mod history_tests {
    use jolt_util::machine_path::MachinePath;

    use gpui::{Empty, TestAppContext};

    use super::FindHistory;

    #[gpui::test]
    fn each_project_of_a_window_has_its_own_searches(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Empty).window_id();
        let [one, two] = [MachinePath::new("/one"), MachinePath::new("/two")];
        cx.update(|cx| {
            for root in [one, two] {
                FindHistory::project_opened(root, Default::default(), cx);
            }
            FindHistory::project_shown(window, one, cx);
            FindHistory::remember(window, 0, "in one".into(), cx);
            FindHistory::project_shown(window, two, cx);
            FindHistory::remember(window, 0, "in two".into(), cx);
            assert_eq!(FindHistory::recents(window, cx)[0], ["in two"]);
            assert_eq!(FindHistory::recents_of(one, cx)[0], ["in one"]);

            FindHistory::project_closed(two, cx);
            FindHistory::project_shown(window, one, cx);
            assert_eq!(FindHistory::recents(window, cx)[0], ["in one"]);
            assert!(FindHistory::recents_of(two, cx)[0].is_empty());
        });
    }
}
