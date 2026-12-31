// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalSearchController.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalSearchSession.kt
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/SelectionManager.java

//! Searching a terminal. The worker looks for the matches.

use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Pixels, Subscription, Window, px};
use jolt_editor::search_component::{SearchComponent, SearchComponentEvent, SearchStatus};
use jolt_protocol::TerminalInput;
use jolt_terminal::{Found, Line, Match, Matches, Query};

use super::rows::Place;
use super::view::TerminalView;

/// `TerminalUi.searchComponentWidth`.
const WIDTH: Pixels = px(500.);
/// `firstOccurrenceAtOrAfterCaret`: a match in the first lines of the view isn't chosen, as the component can hide it.
const LINES_BELOW_TOP: f32 = 3.;

pub(super) struct TerminalSearch {
    pub component: Entity<SearchComponent>,
    query: Query,
    pub matches: Matches,
    pub current: Option<Match>,
    /// The current match hasn't been chosen since the query changed.
    is_new: bool,
    is_invalid: bool,
    _subscription: Subscription,
}

impl TerminalSearch {
    /// For the debug port: the text, the current match and the number of matches.
    pub fn describe(&self) -> serde_json::Value {
        let current = self.current.map(|current| (self.matches.position(current).map(|at| at + 1), current.line));
        serde_json::json!({ "text": self.query.text, "current": current, "count": self.matches.len(), "invalid": self.is_invalid })
    }
}

impl TerminalView {
    /// `startOrActivateSearchSession`.
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let selected = self.selection.as_ref().filter(|selection| !selection.is_empty() && selection.missing(&self.shown).is_none());
            let selected = selected.map(|selection| selection.text(&self.shown));
            let project = window.window_handle().window_id();
            let component = cx.new(|cx| SearchComponent::new(selected, project, cx));
            let subscription = cx.subscribe_in(&component, window, |this, _, event: &SearchComponentEvent, window, cx| match event {
                SearchComponentEvent::Changed => this.query_changed(cx),
                SearchComponentEvent::Step { forward } => this.step_match(*forward, cx),
                SearchComponentEvent::Close => {
                    window.focus(&this.focus_handle(cx), cx);
                    this.end_search(cx);
                }
            });
            self.search = Some(TerminalSearch {
                component,
                query: Query::default(),
                matches: Matches::default(),
                current: None,
                is_new: true,
                is_invalid: false,
                _subscription: subscription,
            });
            self.query_changed(cx);
        }
        if let Some(search) = &self.search {
            search.component.clone().update(cx, |component, cx| component.focus(window, cx));
        }
        cx.notify();
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else { return };
        let (text, options) = (search.component.read(cx).text(cx), search.component.read(cx).options());
        let number = search.query.number + 1;
        search.query = Query { number, text, is_case_sensitive: options.case_sensitive, is_regex: options.regex };
        search.matches = Matches::default();
        (search.is_new, search.is_invalid) = (true, false);
        if search.query.text.is_empty() {
            search.current = None;
        }
        let query = search.query.clone();
        self.say(TerminalInput::Search(query));
        cx.notify();
    }

    /// The search in a terminal that was connected to again.
    pub(super) fn current_query(&mut self) -> Option<Query> {
        let search = self.search.as_mut()?;
        search.matches = Matches::default();
        Some(search.query.clone())
    }

    pub(super) fn end_search(&mut self, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.say(TerminalInput::Search(Query::default()));
            cx.notify();
        }
    }

    /// Takes over new results, or those that new output has changed.
    pub(super) fn take_found(&mut self, found: Found, cx: &mut Context<Self>) {
        let extent = self.shown.extent();
        let content = self.content();
        let from = self.rows.at(content.row_at(self.scrolling.y + LINES_BELOW_TOP * content.row_height)).line;
        let Some(search) = self.search.as_mut().filter(|search| search.query.number == found.query) else { return };
        search.is_invalid = found.is_invalid;
        search.matches.apply(found, extent);
        // The lines are searched from the newest one up.
        if search.matches.have_searched(from) {
            let current = search.current.filter(|current| !search.is_new && search.matches.position(*current).is_some());
            search.current = current.or_else(|| search.matches.first_from(from));
            if std::mem::take(&mut search.is_new) {
                self.show_current_match(cx);
            }
        }
        self.show_search_status(cx);
    }

    pub(super) fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else { return };
        search.current = search.current.and_then(|current| search.matches.step(current, forward));
        self.show_current_match(cx);
        self.show_search_status(cx);
    }

    /// `SelectionManager.updateSelection`: scrolls it to the center unless it is in the visible area.
    fn show_current_match(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.search.as_ref().and_then(|search| search.current) else { return };
        let content = self.content();
        let columns = self.shown.state.size.columns;
        // Only a loaded line has its rows.
        let row_at = |line: &Arc<Line>| line.rows(columns).iter().rposition(|start| *start <= current.start);
        let row = self.shown.line(current.line).and_then(row_at).unwrap_or(0);
        let y = content.y(self.rows.index(Place { line: current.line, row }));
        let is_visible = y >= self.scrolling.y && y + content.row_height <= self.scrolling.y + content.height;
        if !is_visible && !content.is_alternate {
            self.scrolling.scroll_to(y - (content.height - content.row_height) / 2., &content);
        }
        cx.notify();
    }

    fn show_search_status(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &self.search else { return };
        let status = SearchStatus {
            current: search.current.and_then(|current| search.matches.position(current)).map_or(0, |position| position + 1),
            count: search.matches.len(),
            is_bad_pattern: search.is_invalid,
        };
        search.component.clone().update(cx, |component, cx| component.set_status(Some(status), cx));
    }

    /// `layoutSearchComponent`: at the top right, as wide as the view at most.
    pub(super) fn search_component(&self, width: Pixels, cx: &mut Context<Self>) -> Option<Entity<SearchComponent>> {
        let component = self.search.as_ref()?.component.clone();
        component.update(cx, |component, cx| component.set_width(WIDTH.min(width), cx));
        Some(component)
    }
}
