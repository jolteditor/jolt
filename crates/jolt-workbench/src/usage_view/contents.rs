// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView-impl/src/com/intellij/usageView/impl/UsageViewContentManagerImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageViewManagerImpl.java
// - platform/lang-impl/src/com/intellij/find/findInProject/FindInProjectManager.java

//! The Find tool window's tabs: a search each.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, IntoElement, Render, SharedString, Subscription, WeakEntity, Window,
    div, prelude::*,
};

use super::{UsageSearch, UsageView, UsageViewEvent};
use crate::editor_area::EditorArea;
use crate::find_files::FindRequest;

pub(crate) struct UsageTab {
    pub view: Entity<UsageView>,
    pub title: SharedString,
    pub pinned: bool,
    _events: Subscription,
}

pub(crate) enum UsageViewsEvent {
    /// Show the tool window (`showToolWindow`), activating it or not.
    Show(bool),
    /// The last tab closed: the tool window goes.
    Hide,
    /// A search has something to say in a balloon: that it found nothing, or that it left out usages
    /// in the project's configuration files, or both.
    Notify { request: FindRequest, nothing: bool, skipped: bool },
    /// A view's own event, for the frame.
    View(Entity<UsageView>, UsageViewEvent),
}

pub(crate) struct UsageViews {
    root: PathBuf,
    area: WeakEntity<EditorArea>,
    tabs: Vec<UsageTab>,
    selected: usize,
    /// Searches that have found nothing yet, which have no tab, and whether each wants a new one.
    starting: Vec<(UsageTab, bool)>,
}

impl EventEmitter<UsageViewsEvent> for UsageViews {}

impl UsageViews {
    pub fn new(root: PathBuf, area: WeakEntity<EditorArea>) -> Self {
        Self { root, area, tabs: Vec::new(), selected: 0, starting: Vec::new() }
    }

    pub fn tabs(&self) -> &[UsageTab] {
        &self.tabs
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected(&self) -> Option<&Entity<UsageView>> {
        self.tabs.get(self.selected).map(|tab| &tab.view)
    }

    /// `startFindInProject`: the search gets its tab with the first usage found.
    pub fn find(&mut self, search: UsageSearch, new_tab: bool, cx: &mut Context<Self>) {
        let title = search.tab_text(cx).into();
        let (root, area) = (self.root.clone(), self.area.clone());
        let view = cx.new(|cx| UsageView::new(root, search, area, cx));
        let events = cx.subscribe(&view, Self::view_event);
        view.update(cx, |view, cx| view.search(cx));
        self.starting.push((UsageTab { view, title, pinned: false, _events: events }, new_tab));
    }

    fn view_event(&mut self, view: Entity<UsageView>, event: &UsageViewEvent, cx: &mut Context<Self>) {
        let request = view.read(cx).searches_for().find().cloned();
        match event {
            UsageViewEvent::Found => {
                self.add_started(&view, cx);
                cx.emit(UsageViewsEvent::Show(false));
            }
            UsageViewEvent::Finished(count, skipped) => {
                let nothing = *count == 0;
                match request {
                    // `showUsages`: Search Everywhere shows its view whatever was found.
                    None => {
                        self.add_started(&view, cx);
                        cx.emit(UsageViewsEvent::Show(true));
                    }
                    Some(request) => {
                        if nothing {
                            self.starting.retain(|(tab, _)| tab.view != view);
                        } else {
                            cx.emit(UsageViewsEvent::Show(true));
                        }
                        if nothing || *skipped {
                            cx.emit(UsageViewsEvent::Notify { request, nothing, skipped: *skipped });
                        }
                    }
                }
            }
            UsageViewEvent::Done => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.view == view) {
                    self.close(index, cx);
                }
            }
            event => cx.emit(UsageViewsEvent::View(view, event.clone())),
        }
        cx.notify();
    }

    /// Gives a search that had none its tab.
    fn add_started(&mut self, view: &Entity<UsageView>, cx: &mut Context<Self>) {
        if let Some(index) = self.starting.iter().position(|(tab, _)| tab.view == *view) {
            let (tab, new_tab) = self.starting.remove(index);
            self.add(tab, new_tab, cx);
        }
    }

    /// `addContent`: a new tab, or one in the place of the selected tab, or else of the last one
    /// that is neither pinned nor still searching.
    fn add(&mut self, tab: UsageTab, new_tab: bool, cx: &mut Context<Self>) {
        let reusable = |tab: &UsageTab| !tab.pinned && !tab.view.read(cx).is_searching();
        let selected_pinned = self.tabs.get(self.selected).is_some_and(|tab| tab.pinned);
        let place = if new_tab || selected_pinned {
            None
        } else if self.tabs.get(self.selected).is_some_and(reusable) {
            Some(self.selected)
        } else {
            self.tabs.iter().rposition(reusable)
        };
        match place {
            Some(index) => {
                let old = std::mem::replace(&mut self.tabs[index], tab);
                old.view.update(cx, |view, _| view.cancel());
                self.selected = index;
            }
            None => {
                self.tabs.push(tab);
                self.selected = self.tabs.len() - 1;
            }
        }
    }

    pub fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.selected = index;
            cx.notify();
        }
    }

    /// `NextTabAction` and `PreviousTabAction`, round from the other end.
    pub fn select_beside(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count > 1 {
            self.select((self.selected + if forward { 1 } else { count - 1 }) % count, cx);
        }
    }

    pub fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        tab.view.update(cx, |view, _| view.cancel());
        // `ContentManagerImpl.doRemoveContent`: the tab before a removed selected one is selected.
        if self.selected >= index {
            self.selected = self.selected.saturating_sub(1);
        }
        if self.tabs.is_empty() {
            cx.emit(UsageViewsEvent::Hide);
        }
        cx.notify();
    }

    pub fn close_others(&mut self, index: usize, cx: &mut Context<Self>) {
        for other in (0..self.tabs.len()).rev().filter(|other| *other != index) {
            self.close(other, cx);
        }
    }

    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        for index in (0..self.tabs.len()).rev() {
            self.close(index, cx);
        }
    }

    pub fn toggle_pinned(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.pinned = !tab.pinned;
            cx.notify();
        }
    }

    /// Every view, those without a tab yet too.
    pub fn views(&self) -> impl Iterator<Item = &Entity<UsageView>> {
        self.tabs.iter().chain(self.starting.iter().map(|(tab, _)| tab)).map(|tab| &tab.view)
    }

    pub fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        self.selected().map(|view| gpui::Focusable::focus_handle(view, cx))
    }
}

impl Render for UsageViews {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.selected().cloned())
    }
}
