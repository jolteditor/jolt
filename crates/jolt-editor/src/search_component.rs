// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/SearchReplaceComponent.java
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalSearchSession.kt

//! A `SearchReplaceComponent` without replacing, for views other than editors: the search field with Match Case and Regex, the number of
//! results, Previous, Next and Close. The owner searches, and passes the results to `set_status`. The editor has its own, `search_bar`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, WindowId, div, px,
};
use jolt_ui::focus_order::FocusOrder;
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::search_text_area::{self, Rows, SearchTextArea};
use jolt_ui::strings::format_int;
use jolt_ui::text_field::{PlaceholderShows, TextField, TextFieldEvent, TextFieldStyle};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, PerformAction};

use crate::search::{MATCHES_LIMIT, Search, SearchOptions};
use crate::search_bar::{
    ALL_ICONS, Colors, FIELD_STYLE, FindHistory, FindSettings, KEY_CONTEXT, MIN_TEXT, SEARCH_DELAY, SIDE, TOP, close_button, field_frame,
    find_message, first_size, occurrence_button, placed, status_label, status_width, text_width, toolbar_insets,
};

/// `TerminalSearchSession.createSearchComponent`.
const COLUMNS: f32 = 14.;
/// `extraTopBorder` of `configureTerminalSearchReplaceComponent`.
const TOP_BORDER: f32 = 6.;

pub enum SearchComponentEvent {
    /// The text or an option.
    Changed,
    /// Goes to the next match, or to the previous one.
    Step {
        forward: bool,
    },
    Close,
}

/// The results of a search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStatus {
    /// The position of the current match, from 1, or 0.
    pub current: usize,
    pub count: usize,
    pub is_bad_pattern: bool,
}

pub struct SearchComponent {
    field: Entity<TextField>,
    options: SearchOptions,
    /// `None` while the search hasn't finished.
    status: Option<SearchStatus>,
    width: Pixels,
    /// The width of the text's widest line, and the most room it gets, as last laid out.
    text_width: f32,
    text_cap: f32,
    option_buttons: [FocusHandle; 2],
    history: ContextMenu,
    /// The frame, whose project's recent texts it adds to.
    project: WindowId,
    area: Rc<Cell<Bounds<Pixels>>>,
    epoch: usize,
    _subscription: Subscription,
}

impl EventEmitter<SearchComponentEvent> for SearchComponent {}

impl SearchComponent {
    /// Has the last text and options that were looked for, or the `selected` text (`FindUtil.configureFindModel`).
    pub fn new(selected: Option<String>, project: WindowId, cx: &mut Context<Self>) -> Self {
        let last = cx.try_global::<FindSettings>().cloned().unwrap_or_default();
        let options = SearchOptions { case_sensitive: last.options.case_sensitive, regex: last.options.regex, ..SearchOptions::default() };
        let text = match selected {
            Some(selected) if options.regex => crate::search::escape_to_regexp(&selected),
            Some(selected) => selected,
            None if last.text.contains('\n') => String::new(),
            None => last.text,
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.claim_keys(&["up", "down"]);
            field.set_text(&text, cx);
            field
        });
        let subscription = cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.schedule(cx));
        Self {
            field,
            options,
            status: None,
            width: px(0.),
            text_width: 0.,
            text_cap: f32::MAX,
            option_buttons: std::array::from_fn(|_| cx.focus_handle()),
            history: ContextMenu::default(),
            project,
            area: Rc::default(),
            epoch: 0,
            _subscription: subscription,
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text().to_owned()
    }

    pub fn options(&self) -> SearchOptions {
        self.options
    }

    pub fn set_status(&mut self, status: Option<SearchStatus>, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    pub fn set_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    /// `requestFocusInTheSearchFieldAndSelectContent`.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.field.update(cx, |field, cx| field.select_all(cx));
        TextField::focus(&self.field, window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).is_focused(window) || self.option_buttons.iter().any(|button| button.is_focused(window))
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            this.update(cx, |this, cx| {
                if this.epoch == epoch {
                    this.changed(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Also remembers the text and the options for editors (`FindManager.getFindInFileModel`).
    fn changed(&mut self, cx: &mut Context<Self>) {
        let (text, options) = (self.text(cx), self.options);
        let settings = cx.default_global::<FindSettings>();
        settings.text = text;
        settings.options.case_sensitive = options.case_sensitive;
        settings.options.regex = options.regex;
        cx.emit(SearchComponentEvent::Changed);
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        FindHistory::remember(self.project, 0, self.text(cx), cx);
        cx.emit(SearchComponentEvent::Step { forward });
    }

    fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (field, area) = (self.field.clone(), self.area.get());
        FindHistory::show(self, |this| &mut this.history, self.project, 0, field, area, window, cx);
    }

    fn traverse_focus(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = FocusOrder::default().then(self.field.focus_handle(cx), true);
        let order = self.option_buttons.iter().fold(order, |order, button| order.then(button.clone(), true));
        order.go(forward, window, cx);
        cx.notify();
    }

    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" | "EditorDown" | "FindNext" => self.step(true, cx),
            "EditorStartNewLine" | "EditorUp" | "FindPrevious" => self.step(false, cx),
            "EditorEscape" => cx.emit(SearchComponentEvent::Close),
            "ShowSearchHistory" => self.show_history(window, cx),
            "Find" => self.focus(window, cx),
            "EditorTab" => self.traverse_focus(true, window, cx),
            "EditorUnindentSelection" => self.traverse_focus(false, window, cx),
            _ => cx.propagate(),
        }
    }

    /// The text of the status, and whether nothing was found (`setNotFoundBackground`).
    fn status_text(&self, cx: &App) -> (String, bool) {
        let message = |key: &str, args: &[&str]| {
            ActionTexts::message("messages.ApplicationBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
        };
        let text = self.field.read(cx).text();
        let position =
            |current: usize, count: usize| message("editorsearch.current.cursor.position", &[&current.to_string(), &count.to_string()]);
        match self.status {
            _ if text.is_empty() => (position(0, 0), false),
            None => (String::new(), false),
            Some(status) if status.is_bad_pattern => (find_message("find.incorrect.regexp", cx), false),
            _ if Search::is_vague(text, self.options) => (message("editorsearch.empty.string.matches", &[]), false),
            Some(status) if status.count > MATCHES_LIMIT => (message("editorsearch.toomuch", &[&format_int(MATCHES_LIMIT)]), false),
            Some(status) => (position(status.current, status.count), status.count == 0),
        }
    }

    /// `TerminalSearchSession.getEmptyText`.
    fn empty_text(&self, cx: &App) -> String {
        let option = |key: &str| find_message(key, cx).replace('&', "").to_lowercase();
        let chosen: Vec<String> = [(self.options.case_sensitive, "find.case.sensitive"), (self.options.regex, "find.regex")]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, key)| option(key))
            .collect();
        let find = |key: &str, args: &[&str]| ActionTexts::message("messages.FindBundle", key, args, cx).unwrap_or_default().to_string();
        let text = match chosen.as_slice() {
            [] => ActionTexts::message("messages.ApplicationBundle", "editorsearch.search.hint", &[], cx).unwrap_or_default().to_string(),
            [one] => find("emptyText.used.option", &[one]),
            [first, second, ..] => find("emptyText.used.options", &[first, second]),
        };
        let mut letters = text.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }

    fn option_toggled(&mut self, option: fn(&mut SearchOptions) -> &mut bool, cx: &mut Context<Self>) {
        let value = option(&mut self.options);
        *value = !*value;
        self.changed(cx);
    }
}

impl Render for SearchComponent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = Colors::new(theme);
        let (frame, insets) = (field_frame(theme), toolbar_insets(theme));
        let (family, size) = (theme.ui_font_family.clone(), theme.ui_font_size);
        let width = f32::from(self.width);
        let text = self.text(cx);
        let (status, is_not_found) = self.status_text(cx);
        let can_step = self.status.is_some_and(|status| status.count > 0) && !text.is_empty();

        // Laid out as the editor's: the label, Previous, Next and Close, 6 pixels to the right of the field.
        let label_width = status_width(window, cx);
        let style = search_text_area::Style { new_line: false, ..FIELD_STYLE };
        let right_pref = 6. + insets.left + label_width + 26. * 3. + insets.right;
        let splitter = width - 2. * SIDE;
        let cap = (splitter - right_pref - 1. - ALL_ICONS).max(MIN_TEXT);
        let widest = text.split('\n').map(|line| text_width(line, size, window, cx)).fold(0., f32::max);
        (self.text_width, self.text_cap) = (widest, cap);
        let line = FontMetrics::new(&family, size, FontWeight::NORMAL, cx).height as f32;
        let rows = Rows::new(self.field.read(cx), style, line, self.text_width, self.text_cap, cx);
        let row_height = SearchTextArea::height_with_rows(frame, style, rows);
        let columns = COLUMNS * text_width("m", size, window, cx);
        let text_box = columns.max(widest).min(cap) + rows.bar_width();
        let field_pref = SearchTextArea::preferred_width(frame, style, text_box, !text.is_empty(), 2);
        let field_width = first_size(splitter - 1., field_pref, right_pref).round().max(0.);
        let toolbar_x = SIDE + field_width + 1. + 6.;
        let toolbar_width = (splitter - field_width - 1. - 6.).max(0.);

        let empty_text = self.empty_text(cx);
        self.field.update(cx, |field, _| {
            field.set_style(TextFieldStyle {
                font: jolt_ui::fonts::ui_font(&family),
                font_size: size,
                color: if is_not_found { colors.text_error } else { colors.text },
                placeholder_color: colors.placeholder,
                selection: colors.selection,
                caret: colors.caret,
                top_aligned: true,
                placeholder: PlaceholderShows::Focused,
            });
            field.set_placeholder(empty_text);
        });
        let history = SearchTextArea::button(ActionButton::new("history", "expui/inline/searchHistory.svg"))
            .help(search_text_area::history_tooltip(true, cx))
            .on_click(cx.listener(|this, _, window, cx| this.show_history(window, cx)));
        let clear = (!text.is_empty()).then(|| SearchTextArea::clear_button("clear", self.field.clone()));
        let mut area = SearchTextArea::new("search-field", self.field.clone(), frame, style, history, gpui::Empty)
            .rows(rows)
            .place(self.area.clone())
            .clear(clear);
        let toggles: [(&str, &str, &str, fn(&mut SearchOptions) -> &mut bool); 2] = [
            ("match-case", "expui/inline/matchCase.svg", "find.case.sensitive", |options| &mut options.case_sensitive),
            ("regex", "expui/inline/regex.svg", "find.regex", |options| &mut options.regex),
        ];
        for ((id, path, key, option), focus) in toggles.into_iter().zip(&self.option_buttons) {
            let selected = *option(&mut self.options.clone());
            let button = SearchTextArea::option_button(id, path, key, selected, focus, cx);
            area = area.extra(button.on_click(cx.listener(move |this, _, _, cx| this.option_toggled(option, cx))));
        }
        let focus_field = self.field.clone();
        let field = placed(SIDE, TOP, field_width, row_height)
            .overflow_hidden()
            .id("field-box")
            .on_mouse_down(MouseButton::Left, move |_, window, cx| TextField::focus(&focus_field, window, cx))
            .child(area);

        let height = 2. * TOP + row_height;
        let mut right = placed(toolbar_x, TOP, toolbar_width, height - 2. * TOP).overflow_hidden();
        let room = toolbar_width - insets.right - 26.;
        let mut x = insets.left;
        if x + label_width <= room {
            let color = if is_not_found { colors.status_error } else { colors.status };
            right = right.child(status_label(status, color, (x, insets.top), label_width, window, cx));
        }
        x += label_width;
        for forward in [false, true] {
            if x + 26. <= room {
                let mut button = occurrence_button(forward, (x, insets.top), can_step, &colors, window, cx);
                if can_step {
                    button = button.on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)));
                }
                right = right.child(button);
                x += 26.;
            }
        }
        let close = close_button(room, insets.top, &colors, window, cx);
        right = right.child(close.on_click(cx.listener(|_, _, _, cx| cx.emit(SearchComponentEvent::Close))));

        let bar = div()
            .id("search-component")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::perform))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let is_plain = !modifiers.control && !modifiers.alt && !modifiers.platform && !modifiers.function;
                if event.keystroke.key == "tab" && is_plain && this.option_buttons.iter().any(|button| button.is_focused(window)) {
                    this.traverse_focus(!modifiers.shift, window, cx);
                    cx.stop_propagation();
                }
            }))
            .relative()
            .w_full()
            .h(px(height))
            // `SearchReplaceWrapper.paintComponent`.
            .child(placed(6., 0., width - 12., height).rounded(px(7.)).bg(colors.box_fill))
            .child(placed(6., 0., width - 12., height).rounded(px(6.5)).border_1().border_color(colors.box_border))
            .child(field)
            .child(right)
            .children(self.history.render(window));
        div().w(self.width).pt(px(TOP_BORDER)).bg(colors.background).occlude().child(bar)
    }
}
