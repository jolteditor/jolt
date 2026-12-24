// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/speedSearch/ListWithFilter.java.

//! What typing over a list does where it filters the list (`ListWithFilter`): only the items that match show, the
//! closest one selected, and the text typed is in a field above them.

use std::rc::Rc;

use gpui::{AnyElement, App, AppContext as _, Entity, IntoElement as _, ParentElement as _, Styled as _, Window, div};

use crate::ActiveTheme as _;
use crate::closest_match::ClosestMatch;
use crate::field_extensions::Extension;
use crate::form::BorderedField;
use crate::name_matcher::MinusculeMatcher;
use crate::speed_search::{Comparator, SpeedSearch};
use crate::text_field::TextField;

/// `message.noMatchesFound` (`messages.UIBundle`), in place of the list's own empty text.
pub const NO_MATCHES: &str = "No matches found";

pub struct ListFilter {
    pub search: SpeedSearch,
    /// The text the items were last filtered by.
    pattern: Option<String>,
    field: Entity<TextField>,
    shown: Vec<usize>,
    /// The rows noticed as the closest to the pattern, once the items have been filtered.
    closest: Option<ClosestMatch>,
}

impl ListFilter {
    /// A list of `count` items, all of which show.
    pub fn new(count: usize, cx: &mut App) -> Self {
        Self {
            search: SpeedSearch::new(Comparator::LIST_FILTER),
            pattern: None,
            field: cx.new(TextField::new),
            shown: (0..count).collect(),
            closest: None,
        }
    }

    /// The field, which can't have the focus (`setFocusable(false)`).
    pub fn field(&self) -> &Entity<TextField> {
        &self.field
    }

    /// The items that show, by their index.
    pub fn shown(&self) -> &[usize] {
        &self.shown
    }

    /// Whether something is typed (`isHoldingFilter`).
    pub fn is_holding(&self) -> bool {
        self.pattern.is_some()
    }

    /// The matcher of what is typed, for the renderers to mark the matches.
    pub fn matcher(&self) -> Option<Rc<MinusculeMatcher>> {
        self.pattern.as_ref().and_then(|_| self.search.shown_matcher())
    }

    /// Shows all of `count` new items.
    pub fn reset(&mut self, count: usize) {
        self.shown = (0..count).collect();
        self.closest = None;
    }

    /// `onSpeedSearchPatternChanged`, once the text typed has changed: which of `count` items match, by their `text`.
    /// Returns the row to select, if there is any, where `selected` is the item that was.
    pub fn follow(&mut self, count: usize, text: impl Fn(usize) -> String, selected: Option<usize>, cx: &mut App) -> Option<Option<usize>> {
        let typed = self.search.text().filter(|text| !text.is_empty()).map(str::to_owned);
        if typed == self.pattern {
            return None;
        }
        self.pattern = typed;
        let pattern = self.pattern.clone().unwrap_or_default();
        self.field.update(cx, |field, cx| field.set_text(&pattern, cx));
        let texts: Vec<_> = (0..count).map(text).collect();
        let matcher = self.search.matcher(&pattern);
        let shown: Vec<_> = (0..count).filter(|&item| pattern.is_empty() || matcher.matches(&texts[item])).collect();
        let name = |item: usize| texts[item].as_str();
        let closest = self.closest.get_or_insert_with(|| {
            let mut closest = ClosestMatch::default();
            closest.refiltered(&[], &(0..count).collect::<Vec<_>>(), "", name);
            closest
        });
        closest.refiltered(&self.shown, &shown, &pattern, name);
        self.shown = shown;
        let closest = closest.index().filter(|_| self.pattern.is_some());
        let kept = selected.and_then(|selected| self.shown.iter().position(|&item| item == selected));
        Some((!self.shown.is_empty()).then(|| closest.or(kept).unwrap_or(0)))
    }

    /// Filters `count` new items by what is typed already (`rebuildListContent`); a text that none matches goes.
    /// Returns the row to select.
    pub fn refill(&mut self, count: usize, text: impl Fn(usize) -> String) -> Option<usize> {
        self.reset(count);
        if let Some(pattern) = self.pattern.clone() {
            let texts: Vec<_> = (0..count).map(text).collect();
            let matcher = self.search.matcher(&pattern);
            self.shown.retain(|&item| matcher.matches(&texts[item]));
        }
        (!self.shown.is_empty()).then_some(0)
    }

    /// `mySearchField`, `width` wide, while something is typed.
    pub fn render_field(&self, width: f32, on_clear: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> Option<AnyElement> {
        self.pattern.as_ref()?;
        let theme = cx.theme();
        // `noHits`: `LightColors.RED`.
        let no_hits = || theme.color_or("SearchField.errorBackground", 0x743A3A);
        let field = BorderedField::new(self.field.clone(), width)
            .background(if self.shown.is_empty() { no_hits() } else { theme.color_or("TextField.background", 0x1E1F22) })
            .with_extension(Extension::search(false))
            .with_extension(Extension::clear(true, on_clear));
        let background = theme.color_chain(&["Panel.background"], 0x2B2D30);
        Some(div().flex_none().w_full().bg(background).child(field).into_any_element())
    }
}
