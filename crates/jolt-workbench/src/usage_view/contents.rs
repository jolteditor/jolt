// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/usageView/impl/UsageViewContentManagerImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageViewManagerImpl.java
// - platform/lang-impl/src/com/intellij/find/findInProject/FindInProjectManager.java
// - platform/lang-impl/src/com/intellij/find/actions/findUsages.kt

//! The Find tool window's tabs: a search each.

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, WeakEntity, Window, div, prelude::*};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use jolt_editor::{DocumentChange, Editor};

use super::history::UsageHistory;
use super::{UsageSearch, UsageView, UsageViewEvent};
use crate::contents::{Content, ContentManager, Contents};
use crate::editor_area::EditorArea;

pub(crate) enum UsageViewsEvent {
    /// Show the tool window (`showToolWindow`), activating it or not.
    Show(bool),
    /// The last tab closed: the tool window goes.
    Hide,
    /// A search has something to say in a balloon: that it found nothing, or that it left out usages
    /// in the project's configuration files, or both.
    Notify { search: UsageSearch, nothing: bool, skipped: bool },
    /// A view's own event, for the frame.
    View(Entity<UsageView>, UsageViewEvent),
}

pub(crate) struct UsageViews {
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    contents: Contents<UsageView>,
    /// Searches that have found nothing yet, which have no tab, and whether each wants a new one.
    starting: Vec<(Content<UsageView>, bool)>,
    history: UsageHistory,
}

impl EventEmitter<UsageViewsEvent> for UsageViews {}

impl UsageViews {
    pub fn new(root: MachinePathBuf, area: WeakEntity<EditorArea>, cx: &mut App) -> Self {
        Self { root, area, contents: Contents::new(cx), starting: Vec::new(), history: UsageHistory::default() }
    }

    /// `startFindInProject`: the search gets its tab with the first usage found.
    pub fn find(&mut self, search: UsageSearch, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = search.descriptive_name(cx) {
            self.history.add(search.clone(), name);
        }
        let title = search.tab_text(cx).into();
        let (root, area) = (self.root.clone(), self.area.clone());
        let view = cx.new(|cx| UsageView::new(root, search, area, window, cx));
        let events = cx.subscribe(&view, Self::view_event);
        view.update(cx, |view, cx| view.search(cx));
        self.starting.push((Content { view, title, pinned: false, _events: events }, new_tab));
    }

    fn view_event(&mut self, view: Entity<UsageView>, event: &UsageViewEvent, cx: &mut Context<Self>) {
        match event {
            UsageViewEvent::Found => {
                self.add_started(&view, cx);
                cx.emit(UsageViewsEvent::Show(false));
            }
            UsageViewEvent::Finished(count, skipped) => {
                let nothing = *count == 0;
                let search = view.read(cx).searches_for().clone();
                // `showUsages`: Search Everywhere shows its view whatever was found.
                if search.shows_nothing_found() {
                    self.add_started(&view, cx);
                    cx.emit(UsageViewsEvent::Show(true));
                } else {
                    if nothing {
                        self.starting.retain(|(tab, _)| tab.view != view);
                    } else {
                        cx.emit(UsageViewsEvent::Show(true));
                    }
                    if nothing || *skipped {
                        cx.emit(UsageViewsEvent::Notify { search, nothing, skipped: *skipped });
                    }
                }
            }
            UsageViewEvent::Done => {
                if let Some(index) = self.contents.position(&view) {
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
    fn add(&mut self, tab: Content<UsageView>, new_tab: bool, cx: &mut Context<Self>) {
        let reusable = |tab: &Content<UsageView>| !tab.pinned && !tab.view.read(cx).is_searching();
        let contents = &mut self.contents;
        let selected = contents.selected();
        let place = if new_tab || selected.is_some_and(|tab| tab.pinned) {
            None
        } else if selected.is_some_and(reusable) {
            Some(contents.selected)
        } else {
            contents.tabs.iter().rposition(reusable)
        };
        match place {
            Some(index) => {
                let old = std::mem::replace(&mut contents.tabs[index], tab);
                old.view.update(cx, |view, _| view.cancel());
                contents.selected = index;
            }
            None => contents.push(tab),
        }
    }

    /// The last searches (`FindUsagesManager.getHistory`).
    pub fn history(&self) -> &UsageHistory {
        &self.history
    }

    /// Whether results may take the place of the selected tab's (`findUsages.kt`'s `canReuseTab`).
    pub fn can_reuse_tab(&self) -> bool {
        self.contents.selected().is_some_and(|tab| !tab.pinned)
    }

    pub fn document_changed(&mut self, path: &MachinePath, source: &Entity<Editor>, change: &DocumentChange, cx: &mut Context<Self>) {
        self.history.document_changed(path, change);
        for view in self.views().cloned().collect::<Vec<_>>() {
            view.update(cx, |view, cx| view.document_changed(path, source, change, cx));
        }
    }

    /// Whether the tool window's header has a line below: with several tabs, or over a scrolled tree.
    pub fn has_header_line(&self, cx: &App) -> bool {
        self.contents.tabs.len() > 1 || self.contents.selected().is_some_and(|tab| tab.view.read(cx).is_scrolled(cx))
    }

    /// Every view, those without a tab yet too.
    fn views(&self) -> impl Iterator<Item = &Entity<UsageView>> {
        self.contents.tabs.iter().chain(self.starting.iter().map(|(tab, _)| tab)).map(|tab| &tab.view)
    }
}

impl ContentManager for UsageViews {
    type View = UsageView;

    fn contents(&self) -> &Contents<UsageView> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<UsageView> {
        &mut self.contents
    }

    fn closed(&mut self, tab: Content<UsageView>, cx: &mut Context<Self>) {
        tab.view.update(cx, |view, _| view.cancel());
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(UsageViewsEvent::Hide);
    }
}

impl Render for UsageViews {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}
