// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/ui/ComboBoxWithAutoCompletion.kt
// - platform/platform-impl/src/com/intellij/ui/TextFieldWithAutoCompletionListProvider.java
// - platform/analysis-api/src/com/intellij/codeInsight/completion/PlainPrefixMatcher.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/DefaultCharFilter.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/StatisticsUpdate.kt
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupTypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupActionHandler.java

//! Suggestions while typing in an editable combo box (`ComboBoxWithAutoCompletion`): the items that have what is typed in
//! them, in the list that editors show theirs in.

use std::cmp::Ordering;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, WeakEntity, Window, point};
use jolt_ui::combo_box::ComboBox;
use jolt_ui::lookup_popup::{Anchor, Lookup, LookupContents, LookupEvent, LookupItem, LookupKind};
use jolt_ui::name_matcher::MatchingMode;
use jolt_ui::popup_menu::ActionKeystrokes;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActiveTheme, FontMetrics};

use crate::CompletionSettings;
use crate::completion_statistics::{Choice, Choices, CompletionStatistics};
use crate::editor::completion::{PLAIN_TEXT, PrefixMatcher, completion_tips, is_identifier_part};
use crate::feature_usage::{self, FeatureUsage};

/// The list while it shows.
struct Session {
    lookup: Lookup,
    caret: usize,
    /// The items that match, by index.
    shown: Vec<usize>,
    selected: usize,
    /// The user selected an item, which then stays selected.
    touched: bool,
    /// Whether the keys that end a word choose the selected item (`LookupFocusDegree.FOCUSED`).
    focused: bool,
    /// Left or Right is about to move the caret, which the list follows.
    follows: bool,
    tips: Rc<Vec<SharedString>>,
    _closing: Vec<Subscription>,
}

/// The completion of an editable combo box, which lives as long as that.
pub struct TextCompletion {
    combo: WeakEntity<ComboBox>,
    field: Entity<TextField>,
    /// The text as last seen.
    text: String,
    /// The last item chosen, while its text can still take that back.
    choice: Option<Choice>,
    session: Option<Session>,
    on_settings: Rc<dyn Fn(&mut App)>,
    _watching: Vec<Subscription>,
}

/// `getCompletionPrefix`: where the text to complete starts, after the last space.
fn prefix_start(text: &[char], caret: usize) -> usize {
    text[..caret].iter().rposition(|character| matches!(character, ' ' | '\n')).map_or(0, |space| space + 1)
}

/// `PlainPrefixMatcher.prefixMatches`.
fn has(text: &str, prefix: &str) -> bool {
    text.to_lowercase().contains(&prefix.to_lowercase())
}

/// The items with `prefix` in them, those that start with it first, then those chosen before, else by name. What is typed
/// whole comes first of all (`CompletionLookupArrangerImpl.isPrefixItem`). `compare` orders those alike in all that.
pub(crate) fn arrange(
    items: &[SharedString],
    prefix: &str,
    by_name: bool,
    choices: &Choices,
    compare: impl Fn(&str, &str) -> Ordering,
) -> Vec<usize> {
    let lower = prefix.to_lowercase();
    let key = |index: usize| {
        let item = items[index].to_lowercase();
        let starts = item.starts_with(&lower);
        if by_name { (false, false, !starts) } else { (items[index].as_ref() != prefix, item != lower, !starts) }
    };
    let mut found: Vec<usize> = (0..items.len()).filter(|index| has(&items[*index], prefix)).collect();
    found.sort_by(|a, b| {
        key(*a).cmp(&key(*b)).then_with(|| match by_name {
            true => jolt_ui::strings::natural_compare(&items[*a], &items[*b]),
            false => {
                let recent = choices.weight(&items[*b]).cmp(&choices.weight(&items[*a]));
                recent.then_with(|| compare(&items[*a], &items[*b]))
            }
        })
    });
    found
}

/// `String.compareTo`.
fn by_text(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `completeTillTypedCharOccurrence`: the start of an item up to the first `typed` in it that goes on from `prefix`.
fn complete_until(item: &str, prefix: &str, typed: char) -> Option<String> {
    let expanded = format!("{prefix}{typed}");
    let ends = item.match_indices(typed).map(|(at, _)| at + typed.len_utf8());
    has(item, &expanded).then(|| ends.map(|end| &item[..end]).find(|start| has(start, &expanded)).map(str::to_owned)).flatten()
}

impl TextCompletion {
    /// Completes the items of `combo` in it. `on_settings` opens the settings of the list, which its menu has.
    pub fn install(combo: &Entity<ComboBox>, on_settings: impl Fn(&mut App) + 'static, cx: &mut App) {
        let Some(field) = combo.read(cx).editor().cloned() else { return };
        let completion = cx.new(|cx| {
            let changes = cx.subscribe(&field, |this: &mut Self, _, _: &TextFieldEvent, cx| this.changed(cx));
            let moves = cx.observe(&field, |this, _, cx| this.moved(cx));
            let (this, focus) = (cx.weak_entity(), gpui::Focusable::focus_handle(field.read(cx), cx));
            let keys = cx.intercept_keystrokes(move |event, window, cx| {
                if focus.is_focused(window) && this.update(cx, |this, cx| this.key(&event.keystroke, cx)).unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
            cx.on_release(|this, cx| {
                if let Some(session) = this.session.take() {
                    session.lookup.close(cx);
                }
            })
            .detach();
            let text = field.read(cx).text().to_owned();
            Self {
                combo: combo.downgrade(),
                field,
                text,
                choice: None,
                session: None,
                on_settings: Rc::new(on_settings),
                _watching: vec![changes, moves, keys],
            }
        });
        let pressed = completion.downgrade();
        combo.update(cx, |combo, _| {
            combo.set_completed(move |cx| {
                let pressed = pressed.clone();
                cx.defer(move |cx| drop(pressed.update(cx, |this, cx| this.close(cx))));
            });
        });
        cx.observe_release(combo, move |_, _| drop(completion)).detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.take() {
            session.lookup.close(cx);
        }
    }

    fn items(&self, cx: &App) -> Vec<SharedString> {
        self.combo.upgrade().map(|combo| combo.read(cx).items().to_vec()).unwrap_or_default()
    }

    /// What is typed so far of an item, and where it starts.
    fn prefix(&self, cx: &App) -> (usize, String) {
        let field = self.field.read(cx);
        let text: Vec<char> = field.text().chars().collect();
        let caret = field.caret().min(text.len());
        let start = prefix_start(&text, caret);
        (start, text[start..caret].iter().collect())
    }

    /// Calls `then` with the field's window, which can lay out its text.
    fn in_window(&self, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let (this, field) = (cx.weak_entity(), self.field.entity_id());
        cx.defer(move |cx| {
            cx.with_window(field, |window, cx| drop(this.update(cx, |this, cx| then(this, window, cx))));
        });
    }

    /// The document's listener.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let (text, caret, is_edited) = {
            let field = self.field.read(cx);
            (field.text().to_owned(), field.caret(), field.was_edited())
        };
        let before = std::mem::replace(&mut self.text, text);
        if self.text == before {
            return;
        }
        self.choice_changed(&before, cx);
        // `isValueReplaced`: by its owner, cleared, or an item put into the empty field.
        let is_item = before.is_empty() && self.items(cx).iter().any(|item| **item == *self.text);
        if !is_edited || self.text.is_empty() || is_item {
            return self.close(cx);
        }
        let (old, new): (Vec<char>, Vec<char>) = (before.chars().collect(), self.text.chars().collect());
        if let Some(session) = &self.session {
            let was = session.caret;
            // `BackspaceHandler` and `LookupTypedHandler`: the list follows a character more or less before the caret.
            let removed = caret + 1 == was && new.len() + 1 == old.len();
            let added = caret == was + 1 && new.len() == old.len() + 1 && self.adds(new[was], cx);
            if removed || added {
                return self.follow(caret, cx);
            }
            self.close(cx);
        }
        self.request(cx);
    }

    /// `StatisticsUpdate.DocumentChangeListener`: a change in the text of the last choice takes it back.
    fn choice_changed(&mut self, before: &str, cx: &mut Context<Self>) {
        let Some(choice) = &mut self.choice else { return };
        let (old, new) = (before.chars().count(), self.text.chars().count());
        let at = before.chars().zip(self.text.chars()).take_while(|(a, b)| a == b).count();
        if choice.range.start < at && at < choice.range.end {
            CompletionStatistics::taken_back(choice, cx);
            self.choice = None;
        } else if at <= choice.range.start {
            let moved = |place: usize| (place + new).saturating_sub(old);
            choice.range = moved(choice.range.start)..moved(choice.range.end);
        }
    }

    /// `DefaultCharFilter.acceptChar`: whether a character goes on with what is typed.
    fn adds(&self, character: char, cx: &App) -> bool {
        let Some(session) = &self.session else { return false };
        let items = self.items(cx);
        let goes_on = || {
            let field = self.field.read(cx);
            let text: Vec<char> = field.text().chars().collect();
            let start = prefix_start(&text, session.caret.min(text.len()));
            let prefix: String = text[start..session.caret.min(text.len())].iter().collect::<String>() + "-";
            session.shown.iter().filter_map(|index| items.get(*index)).any(|item| has(item, &prefix))
        };
        is_identifier_part(character) || character == '-' && goes_on()
    }

    /// The caret moved without a change of the text.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else { return };
        let field = self.field.read(cx);
        if field.text() != self.text || field.caret() == session.caret && !field.has_selection() {
            return;
        }
        let (caret, was) = (field.caret(), session.caret);
        let follows = std::mem::take(&mut session.follows) && !field.has_selection();
        // `LeftHandler` and `RightHandler`.
        let passed = self.text.chars().nth(was).filter(|_| caret == was + 1);
        if follows && (caret + 1 == was || passed.is_some_and(|passed| self.adds(passed, cx))) {
            self.follow(caret, cx);
        } else {
            self.close(cx);
        }
    }

    fn follow(&mut self, caret: usize, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.caret = caret;
        }
        self.in_window(cx, |this, window, cx| {
            if this.session.is_some() {
                this.show(window, cx);
            }
        });
    }

    /// `showCompletion`: the box's own list goes, and that of the items like what is typed shows (`scheduleAutoPopup`).
    fn request(&mut self, cx: &mut Context<Self>) {
        let combo = self.combo.clone();
        cx.defer(move |cx| drop(combo.update(cx, |combo, cx| combo.close_list(cx))));
        if self.session.is_none() && CompletionSettings::get(cx).auto_popup {
            self.in_window(cx, Self::show);
        }
    }

    /// Shows the items for what is before the caret, or closes the list without any.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = CompletionSettings::get(cx);
        let (start, prefix) = self.prefix(cx);
        let items = self.items(cx);
        let shown = arrange(&items, &prefix, settings.sort_by_name, &CompletionStatistics::of(PLAIN_TEXT, cx), by_text);
        // `hideAutopopupIfMeaningless`: what they say is all there already.
        let rest: String = self.text.chars().skip(start).collect();
        let touched = self.session.as_ref().is_some_and(|session| session.touched);
        let says_nothing = !touched && shown.iter().all(|index| rest.starts_with(items[*index].as_ref()));
        let bounds = self.field.read(cx).bounds_at(start, window, cx);
        let is_focused = self.field.read(cx).is_focused(window);
        let Some(bounds) = bounds.filter(|_| is_focused && !prefix.is_empty() && !shown.is_empty() && !says_nothing) else {
            return self.close(cx);
        };
        let selected = self.session.as_ref().filter(|session| session.touched);
        let selected = selected.and_then(|session| session.shown.get(session.selected));
        let selected = selected.and_then(|current| shown.iter().position(|index| index == current)).unwrap_or(0);
        let tips = match &self.session {
            Some(session) => session.tips.clone(),
            None => {
                let caret = self.field.read(cx).caret();
                let is_inside = self.text.chars().nth(caret).is_some_and(is_identifier_part);
                completion_tips(is_inside, false, true, &settings, cx)
            }
        };
        // `LookupCellRenderer.getMatchingFragments`.
        let matcher = PrefixMatcher::new(prefix, MatchingMode::IgnoreCase);
        let rows = shown.iter().map(|index| LookupItem {
            text: items[*index].clone(),
            matched: matcher.fragments(&items[*index]).unwrap_or_default(),
            ..LookupItem::default()
        });
        let focused = self.session.as_ref().map_or(settings.select_by_characters, |session| session.focused);
        let contents = LookupContents {
            items: Rc::new(rows.collect()),
            header: None,
            selected,
            focused,
            by_name: settings.sort_by_name,
            documents: settings.documentation,
            // For the menu of documentation, which there is none of.
            documents_on_hover: false,
            calculating: false,
            limits: settings.limits,
            kind: LookupKind::Suggestions,
            shows_bulb: settings.shows_bulb,
            tips: tips.clone(),
        };
        let theme = cx.theme();
        let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let line_height = gpui::px(FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx).height as f32);
        let anchor = Anchor { at: point(bounds.left(), bounds.center().y + line_height / 2.), line_height };
        let caret = self.field.read(cx).caret();
        if let Some(session) = &mut self.session {
            (session.shown, session.selected, session.caret) = (shown, selected, caret);
            return session.lookup.update(contents, true, anchor, window, cx);
        }
        let this = cx.weak_entity();
        let on_event = Rc::new(move |event, cx: &mut App| {
            let this = this.clone();
            cx.defer(move |cx| drop(this.update(cx, |this, cx| this.on_event(event, cx))));
        });
        let lookup = Lookup::open(contents, anchor, font, size, on_event, window, cx);
        let _closing = self.closing(window, cx);
        self.session = Some(Session { lookup, caret, shown, selected, touched: false, focused, follows: false, tips, _closing });
    }

    /// What else closes the list: the focus or the window left, the window moved.
    fn closing(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
        let focus = gpui::Focusable::focus_handle(self.field.read(cx), cx);
        let origin = window.bounds().origin;
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.close(cx));
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.close(cx);
            }
        });
        let moved = cx.observe_window_bounds(window, move |this, window, cx| {
            if window.bounds().origin != origin {
                this.close(cx);
            }
        });
        vec![blur, activation, moved]
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut().filter(|session| index < session.shown.len()) {
            (session.selected, session.touched, session.focused) = (index, true, true);
            session.lookup.select(index, cx);
        }
    }

    /// Puts the selected item in the place of what is typed of it, and with `replace` of the rest of the word too.
    fn choose(&mut self, replace: bool, cx: &mut Context<Self>) {
        let items = self.items(cx);
        let chosen = self.session.as_ref().and_then(|session| items.get(*session.shown.get(session.selected)?)).cloned();
        let (start, _) = self.prefix(cx);
        self.close(cx);
        let Some(chosen) = chosen else { return };
        let has_rest = self.field.update(cx, |field, cx| {
            let caret = field.caret();
            let rest = field.text().chars().skip(caret).take_while(|character| is_identifier_part(*character)).count();
            field.replace_range(start, caret, &chosen, cx);
            if replace && rest > 0 {
                let end = field.caret();
                field.replace_range(end, end + rest, "", cx);
            }
            replace && rest > 0
        });
        self.text = self.field.read(cx).text().to_owned();
        let place = start..self.field.read(cx).caret();
        self.choice = Some(CompletionStatistics::chosen(PLAIN_TEXT, &chosen, place, cx));
        // A change after the choice.
        if has_rest {
            self.request(cx);
        }
    }

    /// Whether the completion took the key.
    fn key(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let matches = |id: &str, cx: &App| ActionKeystrokes::matches(id, key, cx);
        if matches("CodeCompletion", cx) {
            self.request(cx);
            return true;
        }
        let Some(session) = &mut self.session else { return false };
        if session.lookup.key(key, cx) {
            return true;
        }
        let (count, selected, page) = (session.shown.len(), session.selected, session.lookup.page(cx));
        // `ScrollingUtil`: up and down go round, pages don't.
        if matches("EditorUp", cx) {
            self.select((selected + count - 1) % count, cx);
        } else if matches("EditorDown", cx) {
            self.select((selected + 1) % count, cx);
        } else if matches("EditorPageUp", cx) {
            self.select(selected.saturating_sub(page - 1), cx);
        } else if matches("EditorPageDown", cx) {
            self.select((selected + page - 1).min(count - 1), cx);
        } else if matches("EditorEscape", cx) {
            self.close(cx);
        } else if matches("EditorChooseLookupItemReplace", cx) {
            FeatureUsage::used(feature_usage::COMPLETION_REPLACE, cx);
            self.choose(true, cx);
        } else if matches("EditorChooseLookupItem", cx) {
            self.choose(false, cx);
        } else if matches("EditorChooseLookupItemDot", cx) {
            FeatureUsage::used(feature_usage::COMPLETION_CONTROL_DOT, cx);
            self.choose(false, cx);
            self.field.update(cx, |field, cx| field.type_text(".", cx));
        } else {
            session.follows = matches("EditorLeft", cx) || matches("EditorRight", cx);
            return self.finish_by(key, cx);
        }
        true
    }

    /// `DefaultCharFilter`'s characters that choose the item selected, whether nothing is left to type of the key.
    fn finish_by(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let mut typed = key.key_char.as_deref().unwrap_or_default().chars();
        let (Some(character), None) = (typed.next(), typed.next()) else { return false };
        let finishes = matches!(character, '.' | ',' | ';' | '=' | ' ' | ':' | '(');
        let Some(session) = self.session.as_ref().filter(|session| session.focused && finishes) else { return false };
        if key.modifiers.control || key.modifiers.platform {
            return false;
        }
        let items = self.items(cx);
        let item = session.shown.get(session.selected).and_then(|index| items.get(*index)).cloned().unwrap_or_default();
        let (start, prefix) = self.prefix(cx);
        let Some(longer) = complete_until(&item, &prefix, character) else {
            // The field types it after the item.
            self.choose(false, cx);
            return false;
        };
        let caret = self.field.update(cx, |field, cx| {
            field.replace_range(start, field.caret(), &longer, cx);
            field.caret()
        });
        self.text = self.field.read(cx).text().to_owned();
        self.follow(caret, cx);
        true
    }

    fn on_event(&mut self, event: LookupEvent, cx: &mut Context<Self>) {
        match event {
            LookupEvent::Selected(row) => self.select(row, cx),
            LookupEvent::Chosen(row) => {
                self.select(row, cx);
                self.choose(false, cx);
            }
            LookupEvent::SortByName(by_name) => {
                self.change_settings(cx, |settings| settings.sort_by_name = by_name);
                self.show_again(cx);
            }
            LookupEvent::ShowsBulb(shows_bulb) => {
                self.change_settings(cx, |settings| settings.shows_bulb = shows_bulb);
                self.show_again(cx);
            }
            LookupEvent::Resized(limits) => self.change_settings(cx, |settings| settings.limits = limits),
            LookupEvent::Settings => {
                self.close(cx);
                let open = self.on_settings.clone();
                cx.defer(move |cx| open(cx));
            }
            // An item has neither documentation nor actions.
            LookupEvent::Document
            | LookupEvent::DocumentsByItself(_)
            | LookupEvent::DocumentsOnHover(_)
            | LookupEvent::DocumentationClosed
            | LookupEvent::Action(..) => {}
        }
    }

    fn change_settings(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut CompletionSettings)) {
        let mut settings = CompletionSettings::get(cx);
        change(&mut settings);
        cx.set_global(settings);
    }

    fn show_again(&mut self, cx: &mut Context<Self>) {
        if let Some(caret) = self.session.as_ref().map(|session| session.caret) {
            self.follow(caret, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[&'static str], prefix: &str, by_name: bool) -> Vec<String> {
        let items: Vec<SharedString> = items.iter().map(|item| SharedString::from(*item)).collect();
        arrange(&items, prefix, by_name, &Choices::default(), by_text).into_iter().map(|index| items[index].to_string()).collect()
    }

    #[test]
    fn what_was_chosen_comes_before_the_others_of_its_kind() {
        let items = ["Feature-x", "mirror/release-1.0", "release-1.0", "release-1.1"].map(SharedString::from);
        let choices = Choices { last: 2, stamps: [("mirror/release-1.0".to_owned(), 1), ("release-1.1".to_owned(), 2)].into() };
        assert_eq!(arrange(&items, "re", false, &choices, by_text), [3, 2, 1, 0]);
        assert_eq!(arrange(&items, "re", true, &choices, by_text), [2, 3, 0, 1]);
    }

    #[test]
    fn what_starts_as_typed_is_first() {
        let items = ["bugfix/main-menu", "main", "mirror/feature/one", "mirror/main", "mirror/release-1.0", "release-1.1", "release-1.0"];
        assert_eq!(texts(&items, "mai", false), ["main", "bugfix/main-menu", "mirror/main"]);
        assert_eq!(texts(&items, "re", false), ["release-1.0", "release-1.1", "mirror/feature/one", "mirror/release-1.0"]);
        assert!(texts(&items, "zz", false).is_empty());
    }

    #[test]
    fn capitals_come_first_unless_by_name() {
        assert_eq!(texts(&["b-re", "Z-re", "a-re"], "re", false), ["Z-re", "a-re", "b-re"]);
        assert_eq!(texts(&["b-re", "Z-re", "a-re"], "re", true), ["a-re", "b-re", "Z-re"]);
    }

    #[test]
    fn a_prefix_starts_after_the_last_space() {
        let text: Vec<char> = "one two".chars().collect();
        assert_eq!((prefix_start(&text, 7), prefix_start(&text, 3), prefix_start(&text, 4)), (4, 0, 4));
    }

    #[test]
    fn a_character_of_the_item_completes_up_to_it() {
        assert_eq!(complete_until("release-1.0.2", "rel", '.'), None);
        assert_eq!(complete_until("release-1.0.2", "release-1", '.').as_deref(), Some("release-1."));
        assert_eq!(complete_until("mirror/release-1.0", "SE-1", '.').as_deref(), Some("mirror/release-1."));
    }
}
