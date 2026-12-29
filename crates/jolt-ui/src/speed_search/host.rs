// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/speedSearch/SpeedSearchActionHandler.kt
// - platform/platform-impl/src/com/intellij/ui/SpeedSearchBase.java

//! The speed search as a component has it: its popup, its keys and what they select.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, InputHandler, InteractiveElement, IntoElement as _, KeyBinding, KeyDownEvent,
    ParentElement as _, Pixels, Point, Subscription, UTF16Selection, Window, actions, point, px, size,
};

use super::{Comparator, SearchPopup, is_delete_word_keystroke, starts_search};
use crate::PerformAction;
use crate::balloon::Position;
use crate::got_it_tooltip::{self, GotItText, GotItTooltip};
use crate::list_selection::ListSelection;
use crate::name_matcher::MinusculeMatcher;
use crate::notification_balloon::escape_html;
use crate::popup_menu::ActionShortcuts;

actions!(speed_search, [SpeedSearchEscape, SpeedSearchBackspace, SpeedSearchDeleteWord]);

/// The speed search's keys in a component's key context, ahead of the keymap's: Escape and the
/// delete-last-word action (registered on the component) while the popup shows, and a plain
/// Backspace, which `IdeKeyEventDispatcher` keeps from the keymap then (`SpeedSearchSupply.getSupply`).
pub fn bind_keys(context: &'static str, cx: &mut App) {
    super::init(cx);
    let delete_word = if cfg!(target_os = "macos") { "cmd-backspace" } else { "ctrl-backspace" };
    cx.bind_keys([
        KeyBinding::new("escape", SpeedSearchEscape, Some(context)),
        KeyBinding::new("backspace", SpeedSearchBackspace, Some(context)),
        KeyBinding::new(delete_word, SpeedSearchDeleteWord, Some(context)),
    ]);
}

/// A component's speed search: its popup while it shows, and the matcher for the pattern last
/// matched (`SpeedSearchComparator.getRecentSearchText`).
pub struct SpeedSearch {
    comparator: Comparator,
    popup: Option<SearchPopup>,
    matcher: Option<(String, Rc<MinusculeMatcher>)>,
    /// Where the popup was placed in the window, for an input method's candidate window.
    popup_origin: Point<Pixels>,
    /// The middle of the field's right edge in the window while the popup shows.
    field_end: Rc<Cell<Option<Point<Pixels>>>>,
    focus_changes: Vec<Subscription>,
    /// The search goes on without the focus and after the keys that end others, until Escape (`isStickySearch`).
    sticky: bool,
    /// The text of a sticky search while the component doesn't have the focus (`SEARCH_TEXT_KEY`).
    kept: Option<String>,
    /// The pattern the host was last told (`myLastPattern`).
    pattern: String,
}

impl SpeedSearch {
    pub fn new(comparator: Comparator) -> Self {
        Self {
            comparator,
            popup: None,
            matcher: None,
            popup_origin: Point::default(),
            field_end: Rc::default(),
            focus_changes: Vec::new(),
            sticky: false,
            kept: None,
            pattern: String::new(),
        }
    }

    /// For a component that shows only what matches (`TableSpeedSearchBase.setFilteringMode`): the search goes on without the focus and
    /// after Enter, Left, Right and the page keys, until Escape.
    pub fn set_sticky(&mut self) {
        self.sticky = true;
    }

    /// Whether the popup shows, or will again with the focus (`isPopupActive`).
    pub fn is_active(&self) -> bool {
        self.popup.is_some() || self.kept.is_some()
    }

    /// The pattern while the popup shows.
    pub fn text(&self) -> Option<&str> {
        self.popup.as_ref().map(SearchPopup::text)
    }

    /// The matcher while the popup shows, for the renderers to mark the matches.
    pub fn shown_matcher(&self) -> Option<Rc<MinusculeMatcher>> {
        self.matcher.as_ref().filter(|_| self.is_active()).map(|(_, matcher)| matcher.clone())
    }

    /// Takes the popup away.
    fn take_popup(&mut self) -> Option<SearchPopup> {
        self.field_end.set(None);
        self.popup.take()
    }

    pub(crate) fn popup_mut(&mut self) -> Option<&mut SearchPopup> {
        self.popup.as_mut()
    }

    /// `SpeedSearchComparator.obtainMatcher`, kept for the renderers.
    pub fn matcher(&mut self, pattern: &str) -> Rc<MinusculeMatcher> {
        if let Some((recent, matcher)) = &self.matcher
            && recent == pattern
        {
            return matcher.clone();
        }
        let matcher = Rc::new(self.comparator.matcher(pattern));
        self.matcher = Some((pattern.to_owned(), matcher.clone()));
        matcher
    }
}

/// A component with a speed search (`SpeedSearchBase`'s abstract methods, then its own).
pub trait SpeedSearchHost: Focusable + Sized + 'static {
    fn speed_search(&mut self) -> &mut SpeedSearch;

    /// Whether this one has a speed search.
    fn can_search(&self) -> bool;

    fn element_count(&self) -> usize;

    /// `getElementText`; an element without one matches nothing.
    fn element_text(&self, index: usize, cx: &App) -> Option<String>;

    /// `getSelectedIndex`.
    fn selected_element(&self) -> Option<usize>;

    /// `selectElement`.
    fn select_element(&mut self, index: usize, cx: &mut Context<Self>);

    /// The rows selected, of a list or a table in which several can be (`ListSelectionModel`).
    fn selected_rows(&self) -> Option<&ListSelection> {
        None
    }

    fn set_selected_rows(&mut self, _: ListSelection, _: &mut Context<Self>) {}

    /// The row an element is in.
    fn row_of_element(&self, index: usize) -> usize {
        index
    }

    /// The pattern of a sticky search changed (`onSearchFieldUpdated`); without one there is no matcher.
    fn pattern_changed(&mut self, _: Option<Rc<MinusculeMatcher>>, _: &mut Context<Self>) {}

    /// `MySelectAllAction` of `ListSpeedSearch` and `TableSpeedSearch`, which has Select All's shortcut while the popup shows: selects
    /// the matches or, if they are what is selected, the anchor alone and then the first match from it. Returns whether the popup shows.
    fn select_all_found(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(selection) = self.selected_rows().cloned() else { return false };
        let Some(text) = self.speed_search().text().map(|text| text.trim().to_owned()) else { return false };
        let matching = (0..self.element_count()).filter(|&index| self.element_matches(index, &text, cx));
        let mut matching: Vec<usize> = matching.collect::<Vec<_>>().into_iter().map(|index| self.row_of_element(index)).collect();
        matching.dedup();
        let Some(&first) = matching.first() else { return true };
        if selection.rows().eq(matching.iter().copied()) {
            self.set_selected_rows(ListSelection::single(selection.anchor().unwrap_or(first)), cx);
            let found = self.find_element(&text, cx);
            self.update_search_selection(found, cx);
        } else {
            let anchor = self.find_element(&text, cx).map_or(first, |index| self.row_of_element(index));
            self.set_selected_rows(ListSelection::of(matching, anchor), cx);
        }
        true
    }

    /// `isMatchingElement`.
    fn element_matches(&mut self, index: usize, pattern: &str, cx: &App) -> bool {
        let Some(text) = self.element_text(index, cx) else { return false };
        self.speed_search().matcher(pattern).matching_fragments(&text).is_some()
    }

    /// `findElement`: the first match from the selected element down, then from the top to it.
    fn find_element(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        self.find_element_in_order(pattern, cx)
    }

    /// `SpeedSearchBase`'s own `findElement`.
    fn find_element_in_order(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        let pattern = pattern.trim();
        let start = self.selected_element().unwrap_or(0);
        (start..self.element_count()).chain(0..start).find(|&index| self.element_matches(index, pattern, cx))
    }

    /// `findNextElement` and `findPreviousElement`: the next match past the selected element, round
    /// from the other end (`UISettings.cycleScrolling`, on by default), else the selected element
    /// if it matches.
    fn find_next_element(&mut self, pattern: &str, down: bool, cx: &App) -> Option<usize> {
        let pattern = pattern.trim();
        let count = self.element_count();
        let selected = self.selected_element();
        let found = if down {
            let from = selected.map_or(0, |index| index + 1);
            (from..count).chain(0..count).find(|&index| self.element_matches(index, pattern, cx))
        } else {
            (0..selected?).rev().chain((0..count).rev()).find(|&index| self.element_matches(index, pattern, cx))
        };
        found.or_else(|| selected.filter(|&index| self.element_matches(index, pattern, cx)))
    }

    /// `findFirstElement` and `findLastElement`.
    fn find_edge_element(&mut self, pattern: &str, first: bool, cx: &App) -> Option<usize> {
        let pattern = pattern.trim();
        let mut all = 0..self.element_count();
        if first {
            all.find(|&index| self.element_matches(index, pattern, cx))
        } else {
            all.rev().find(|&index| self.element_matches(index, pattern, cx))
        }
    }

    /// `findAndSelectElement` and `adjustSelection`, for a field outside the component: selects the first match from the selected
    /// element on or, for one of the keys "up", "down", "home" and "end", the match that it goes to.
    fn select_match(&mut self, key: Option<&str>, pattern: &str, cx: &mut Context<Self>) {
        let found = match key {
            None => self.find_element(pattern, cx),
            Some(key @ ("up" | "down")) => self.find_next_element(pattern, key == "down", cx),
            Some(key) => self.find_edge_element(pattern, key == "home", cx),
        };
        if let Some(index) = found {
            self.select_element(index, cx);
        }
    }

    /// `SearchPopup.updateSelection`: a match is selected and the text shows normally; without
    /// one the text turns red and the selection stays.
    fn update_search_selection(&mut self, found: Option<usize>, cx: &mut Context<Self>) {
        self.show_search_selection(found, cx);
    }

    /// `SpeedSearchBase`'s own `updateSelection`.
    fn show_search_selection(&mut self, found: Option<usize>, cx: &mut Context<Self>) {
        if let Some(index) = found {
            self.select_element(index, cx);
        }
        if let Some(popup) = &mut self.speed_search().popup {
            popup.set_error(found.is_none());
        }
        cx.notify();
    }

    /// What typing `text` does while no popup shows. A component with a search field of its own can take it there.
    fn start_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_search(text, window, cx);
    }

    /// `SpeedSearchBase.showPopup`: the popup with `text`, the first match from the selection
    /// selected. It closes when the component loses the focus (`focusLost`).
    fn show_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_search() {
            return;
        }
        // From a menu the component may not have the focus yet, without which the popup would never close.
        let focus = self.focus_handle(cx);
        if !focus.contains_focused(window, cx) {
            window.focus(&focus, cx);
        }
        self.speed_search().popup = Some(SearchPopup::new(text));
        self.speed_search().kept = None;
        self.search_text_changed(!text.is_empty(), cx);
        if self.speed_search().focus_changes.is_empty() {
            let focus = self.focus_handle(cx);
            let lost = cx.on_blur(&focus, window, |this, _, cx| this.search_focus_lost(cx));
            let gained = cx.on_focus(&focus, window, |this, window, cx| {
                if let Some(text) = this.speed_search().kept.clone() {
                    this.start_search(&text, window, cx);
                }
            });
            self.speed_search().focus_changes = vec![lost, gained];
        }
    }

    /// `manageSearchPopup(null)` by a key that goes on to the component: the popup goes, and with it the renderers' highlights,
    /// unless the search is a sticky one.
    fn hide_search(&mut self, cx: &mut Context<Self>) {
        let search = self.speed_search();
        if !search.sticky && search.take_popup().is_some() {
            search.matcher = None;
            cx.notify();
        }
    }

    /// `focusLost`: a sticky search keeps its text, and what matches.
    fn search_focus_lost(&mut self, cx: &mut Context<Self>) {
        let search = self.speed_search();
        let Some(popup) = search.take_popup() else { return };
        search.kept = Some(popup.text().to_owned()).filter(|text| search.sticky && !text.is_empty());
        if search.kept.is_none() {
            search.matcher = None;
        }
        cx.notify();
    }

    /// Escape (`hidePopup`, then `SearchPopup.processKeyEvent`, which looks for the empty text): ends the search, and selects the
    /// first element when none is selected; of several selected rows of a list or a table the first stays selected.
    fn cancel_search(&mut self, cx: &mut Context<Self>) {
        let search = self.speed_search();
        search.take_popup();
        search.kept = None;
        self.tell_pattern(cx);
        let found = self.find_element("", cx);
        self.update_search_selection(found, cx);
        self.speed_search().matcher = None;
        cx.notify();
    }

    /// `updateLastPattern`.
    fn tell_pattern(&mut self, cx: &mut Context<Self>) {
        let search = self.speed_search();
        let pattern = search.text().unwrap_or_default().to_owned();
        if !search.sticky || pattern == search.pattern {
            return;
        }
        search.pattern.clone_from(&pattern);
        let matcher = (!pattern.is_empty()).then(|| search.matcher(&pattern));
        self.pattern_changed(matcher, cx);
    }

    /// The field's caret blinks (`TextField.caretBlinkRate`), starting over after each change.
    fn start_search_blink(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = &self.speed_search().popup else { return };
        let epoch = popup.blink_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let blinked = this.update(cx, |this, cx| {
                    let popup = this.speed_search().popup.as_mut().filter(|popup| popup.blink_epoch == epoch)?;
                    popup.blink();
                    cx.notify();
                    Some(())
                });
                if !matches!(blinked, Ok(Some(()))) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The pattern changed: find from the selection again (`processKeyEvent` with no navigation
    /// key: `findElement`). What was `inserted` is looked for among the rows that showed before too (`PlainDocument.insertString`).
    fn search_text_changed(&mut self, inserted: bool, cx: &mut Context<Self>) {
        let Some(text) = self.speed_search().text().map(str::to_owned) else { return };
        if inserted
            && self.speed_search().sticky
            && let Some(index) = self.find_element(&text, cx)
        {
            self.select_element(index, cx);
        }
        self.tell_pattern(cx);
        let found = self.find_element(&text, cx);
        self.update_search_selection(found, cx);
        self.start_search_blink(cx);
    }

    /// `SpeedSearchBase.processKeyEvent`, for the keys that close the popup and go on to the
    /// component: the page keys. Typed text comes through [`SpeedSearchInput`], as Swing's speed
    /// search takes typed characters and input methods' text; the other keys through actions.
    fn search_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if self.can_search() && !modifiers.alt && !modifiers.shift && matches!(event.keystroke.key.as_str(), "pageup" | "pagedown") {
            self.hide_search(cx);
        }
        if crate::list_popup::is_paste(&event.keystroke, cx) && self.paste_in_search(cx) {
            cx.stop_propagation();
        }
    }

    /// The field's `paste` while the popup shows: a line's end becomes a space (`filterNewlines`). Whether there was text for it.
    fn paste_in_search(&mut self, cx: &mut Context<Self>) -> bool {
        let text = crate::clipboard::read(cx).filter(|text| !text.is_empty());
        let Some((popup, text)) = self.speed_search().popup.as_mut().zip(text) else { return false };
        popup.compose(&text.replace(['\n', '\r'], " "), false);
        self.search_text_changed(true, cx);
        true
    }

    /// The keymap's navigation actions while the popup shows (`getNavigationKeyCode`): caret up and
    /// Find Previous go to the previous match, caret down and Find Next to the next, line start and
    /// end to the first and last; the speed search action (and Find) opens the popup.
    fn search_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // The delete-last-word action, registered on the component, outranks the keymap's action
        // for its shortcut (Delete's Cmd+Backspace) while it's enabled.
        if is_delete_word_keystroke() && self.delete_search_word(cx) {
            return;
        }
        if self.can_search() && matches!(action.id.as_ref(), "SpeedSearch" | "Find") {
            if !self.speed_search().is_active() {
                self.start_search("", window, cx);
                self.show_search_tip(window, cx);
            }
            return;
        }
        // Files are for the component (`PasteAction.update`).
        if action.id == "$Paste" && !crate::clipboard::has_files(cx) && self.paste_in_search(cx) {
            return;
        }
        let key = match action.id.as_ref() {
            "EditorUp" | "FindPrevious" => "up",
            "EditorDown" | "FindNext" => "down",
            "EditorLineStart" => "home",
            "EditorLineEnd" => "end",
            _ => return cx.propagate(),
        };
        if !self.search_navigate(key, cx) {
            cx.propagate();
        }
    }

    /// `SpeedSearchActionHandler.showGotItTooltip`, for a search that the shortcut opened: typing does it too.
    fn show_search_tip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match ActionShortcuts::text("SpeedSearch", cx) {
            Some(shortcut) => {
                format!("Type any symbol to open the search box. Pressing {} is not necessary.", escape_html(&shortcut))
            }
            None => "Type any symbol to open the search box. Invoking the action manually is not necessary.".to_owned(),
        };
        let tooltip = GotItTooltip::new("speed.search.shown", GotItText::new(text))
            .position(Position::AtRight)
            .close_keys(&["escape", "enter", "space"]);
        let end = Rc::downgrade(&self.speed_search().field_end);
        got_it_tooltip::show_once(tooltip, Rc::new(move |_, _| end.upgrade()?.get()), window, cx);
    }

    /// Up, Down, Home and End while the popup shows (its key listener takes them before the
    /// component's input map): the previous, next, first or last match. Whether it did.
    fn search_navigate(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.speed_search().text().map(str::to_owned) else { return false };
        let found = match key {
            "up" => self.find_next_element(&text, false, cx),
            "down" => self.find_next_element(&text, true, cx),
            "home" => self.find_edge_element(&text, true, cx),
            _ => self.find_edge_element(&text, false, cx),
        };
        self.update_search_selection(found, cx);
        true
    }

    /// Escape while the popup shows hides it (`hidePopup`), and goes no further.
    fn speed_search_escape(&mut self, _: &SpeedSearchEscape, _: &mut Window, cx: &mut Context<Self>) {
        if self.speed_search().is_active() {
            self.cancel_search(cx);
        } else {
            cx.propagate();
        }
    }

    /// A plain Backspace: the pattern's last character while the popup shows, else the keymap's action.
    fn speed_search_backspace(&mut self, _: &SpeedSearchBackspace, _: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.speed_search().popup else { return cx.propagate() };
        popup.backspace();
        self.search_text_changed(false, cx);
    }

    /// The delete-last-word action, enabled while the popup shows a pattern; the shortcut goes on
    /// (to the keymap's Delete) otherwise.
    fn speed_search_delete_word(&mut self, _: &SpeedSearchDeleteWord, _: &mut Window, cx: &mut Context<Self>) {
        if !self.delete_search_word(cx) {
            cx.propagate();
        }
    }

    /// Deletes the pattern's last word. Whether there was a pattern.
    fn delete_search_word(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(popup) = self.speed_search().popup.as_mut().filter(|popup| !popup.text().is_empty()) else { return false };
        if popup.delete_last_word() {
            self.search_text_changed(false, cx);
        }
        true
    }

    /// `manageSearchPopup`: the popup in the window's popup layer at the view's top left, its height
    /// above it, no higher than the window's content (`moveSearchPopup`).
    fn render_search_popup(&mut self, view: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.speed_search().popup.as_ref()?;
        let top = (view.y - px(popup.size(window, cx).height)).max(px(crate::dialog::content_top(window, cx)));
        let origin = point(view.x, top);
        let shown = gpui::deferred(gpui::anchored().position(origin).child(popup.render(window, cx))).with_priority(1);
        let end = origin + popup.field_end(window, cx);
        let search = self.speed_search();
        search.popup_origin = origin;
        search.field_end.set(Some(end));
        Some(shown.into_any_element())
    }

    /// The speed search's keys and actions on the component's element.
    fn with_speed_search_keys<E: InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_key_down(cx.listener(Self::search_key))
            .on_action(cx.listener(Self::search_action))
            .on_action(cx.listener(Self::speed_search_escape))
            .on_action(cx.listener(Self::speed_search_backspace))
            .on_action(cx.listener(Self::speed_search_delete_word))
    }
}

/// The text typed over a component with a speed search (`SpeedSearchBase.processKeyEvent` for typed
/// characters, `processInputMethodEvent` for input methods), for [`Window::handle_input`]: the
/// pattern is the text, its caret at the end.
pub struct SpeedSearchInput<H>(pub Entity<H>);

impl<H: SpeedSearchHost> InputHandler for SpeedSearchInput<H> {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, cx: &mut App) -> Option<String> {
        self.0.update(cx, |host, _| {
            let text = host.speed_search().text().unwrap_or_default();
            let (start, end) = (utf16_to_byte(text, range.start), utf16_to_byte(text, range.end));
            *adjusted = Some(byte_to_utf16(text, start)..byte_to_utf16(text, end));
            Some(text[start..end].to_owned())
        })
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut App) -> Option<UTF16Selection> {
        let end = self.0.update(cx, |host, _| host.speed_search().text().map_or(0, |text| byte_to_utf16(text, text.len())));
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.0.update(cx, |host, _| {
            let popup = host.speed_search().popup.as_ref()?;
            let range = popup.marked_range()?;
            Some(byte_to_utf16(popup.text(), range.start)..byte_to_utf16(popup.text(), range.end))
        })
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.0.update(cx, |host, _| {
            if let Some(popup) = &mut host.speed_search().popup {
                popup.unmark();
            }
        });
    }

    /// Typed or committed text: into the pattern while the popup shows; otherwise a letter, digit
    /// or punctuation mark opens it (`processKeyEvent`), as does text an input method commits from
    /// a composition (`processInputMethodEvent`: anything but a space).
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |host, cx| {
            // Enter goes on to the component, and isn't text.
            if !host.can_search() || text.chars().all(char::is_control) {
                return;
            }
            if let Some(popup) = &mut host.speed_search().popup {
                popup.compose(text, false);
                host.search_text_changed(true, cx);
            } else if text.chars().next().is_some_and(starts_search) {
                host.start_search(text, window, cx);
            }
        });
    }

    /// Text an input method is composing: in the pattern, underlined, and matched as typed; a
    /// composition that doesn't start with a space opens the popup.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.update(cx, |host, cx| {
            if !host.can_search() {
                return;
            }
            if !host.speed_search().is_active() {
                if text.is_empty() || text.starts_with(' ') {
                    return;
                }
                host.start_search("", window, cx);
            }
            if let Some(popup) = &mut host.speed_search().popup {
                popup.compose(text, true);
                host.search_text_changed(true, cx);
            }
        });
    }

    /// The caret's place in the popup's field, for the input method's candidate window.
    fn bounds_for_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        let (popup, origin) = self.0.update(cx, |host, _| {
            let search = host.speed_search();
            Some((search.popup.clone()?, search.popup_origin))
        })?;
        let (start, x) = popup.text_x(utf16_to_byte(popup.text(), range.start), window, cx);
        let height = popup.size(window, cx).height;
        Some(Bounds::new(point(origin.x + px(start + x), origin.y), size(px(1.), px(height))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
}

fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().map(char::len_utf16).sum()
}

fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units >= utf16 {
            return byte;
        }
        units += ch.len_utf16();
    }
    text.len()
}
