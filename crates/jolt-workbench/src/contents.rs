// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/content/impl/ContentManagerImpl.java

//! A tool window's tabs, which can be pinned and closed.

use gpui::{App, Context, Entity, FocusHandle, Focusable, Render, SharedString, Subscription};
use jolt_ui::content_tab_strip::ContentTabStrip;

/// A tab (`Content`).
pub(crate) struct Content<V> {
    pub view: Entity<V>,
    pub title: SharedString,
    pub pinned: bool,
    /// What its owner hears of it.
    pub _events: Subscription,
}

pub(crate) struct Contents<V> {
    pub tabs: Vec<Content<V>>,
    pub selected: usize,
    /// Where the header shows them.
    pub strip: ContentTabStrip,
}

impl<V> Contents<V> {
    pub fn new(cx: &mut App) -> Self {
        Self { tabs: Vec::new(), selected: 0, strip: ContentTabStrip::new(cx) }
    }

    pub fn selected(&self) -> Option<&Content<V>> {
        self.tabs.get(self.selected)
    }

    pub fn position(&self, view: &Entity<V>) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.view == *view)
    }

    /// Adds a tab at the end and selects it.
    pub fn push(&mut self, tab: Content<V>) {
        self.tabs.push(tab);
        self.selected = self.tabs.len() - 1;
    }

    /// `doRemoveContent`: the tab before a removed selected one is selected.
    pub fn remove(&mut self, index: usize) -> Content<V> {
        let tab = self.tabs.remove(index);
        if self.selected >= index {
            self.selected = self.selected.saturating_sub(1);
        }
        tab
    }
}

/// What has such tabs.
pub(crate) trait ContentManager: Sized + 'static {
    type View: Render + Focusable;

    fn contents(&self) -> &Contents<Self::View>;
    fn contents_mut(&mut self) -> &mut Contents<Self::View>;
    /// A tab was closed.
    fn closed(&mut self, _: Content<Self::View>, _: &mut Context<Self>) {}
    /// The last tab was closed: the tool window goes.
    fn emptied(&mut self, cx: &mut Context<Self>);
    /// `Content.isPinnable`.
    fn has_pins(&self) -> bool {
        true
    }
    /// Whether an only tab is drawn as nothing but its text (`SIMPLIFIED_TAB_RENDERING_KEY`).
    fn simplifies_only_tab(&self) -> bool {
        false
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.contents().tabs.len() {
            self.contents_mut().selected = index;
            cx.notify();
        }
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        self.close_now(index, cx);
    }

    fn close_now(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.contents().tabs.len() {
            return;
        }
        let tab = self.contents_mut().remove(index);
        let view = tab.view.clone();
        self.closed(tab, cx);
        if self.contents().tabs.is_empty() {
            self.emptied(cx);
        }
        // Kept until the frame has handled the events, which looks whether the focus was in the tab.
        cx.defer(move |_| drop(view));
        cx.notify();
    }

    fn close_others(&mut self, index: usize, cx: &mut Context<Self>) {
        for other in (0..self.contents().tabs.len()).rev().filter(|other| *other != index) {
            self.close(other, cx);
        }
    }

    fn close_all(&mut self, cx: &mut Context<Self>) {
        for index in (0..self.contents().tabs.len()).rev() {
            self.close(index, cx);
        }
    }

    fn toggle_pinned(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.contents_mut().tabs.get_mut(index) {
            tab.pinned = !tab.pinned;
            cx.notify();
        }
    }

    fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        self.contents().selected().map(|tab| tab.view.focus_handle(cx))
    }
}
