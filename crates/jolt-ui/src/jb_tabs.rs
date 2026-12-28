// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/JBTabsPresentation.kt
// - platform/platform-api/src/com/intellij/ui/tabs/TabsListener.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/DragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt

//! Tabs with an icon, a text and buttons, above, below or beside what they show: `JBTabsImpl`, which tool windows and dialogs use
//! where a [`TabbedPane`](crate::tabbed_pane::TabbedPane) has too little to offer. The editor's tabs share their layout.

mod arrange;
mod draw;
mod input;
mod tab;

pub mod drag;
pub mod drop;
pub mod hidden;
pub mod label;
pub mod layout;
pub mod rows;
pub mod scroll;
pub mod side_divider;

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Edges, EventEmitter, FocusHandle, Pixels, Point, SharedString, Task, WeakEntity, Window};

use crate::list_popup::PopupWindow;
use crate::popup_menu::{ContextMenu, MenuEntry};
use crate::splitter::DividerMove;
use crate::strings::natural_compare;
use scroll::TabsScroll;
use tab::Alert;
pub use tab::{SideComponent, TabAction, TabInfo, TabsTitle};

/// `JBTabsPosition`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TabsPosition {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl TabsPosition {
    pub fn is_side(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Where the selected tab's toolbar and side component go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidePlacement {
    /// `setSideComponentVertical`: beside the content, else above it or on the tabs.
    pub vertical: bool,
    /// `setSideComponentOnTabs`: beside a single row of tabs above the content.
    pub on_tabs: bool,
    /// `setSideComponentBefore`: a vertical one is left of the content.
    pub before: bool,
}

impl Default for SidePlacement {
    fn default() -> Self {
        Self { vertical: false, on_tabs: true, before: true }
    }
}

/// `TabListOptions` and the rest of `JBTabsPresentation`.
#[derive(Clone)]
pub struct JbTabsOptions {
    pub position: TabsPosition,
    /// One row that scrolls, else as many as it takes. Tabs at a side are always in one column.
    pub single_row: bool,
    pub hide_tabs: bool,
    /// The line under the tabs.
    pub show_border: bool,
    pub side: SidePlacement,
    /// `isTabDraggingEnabled`.
    pub draggable: bool,
    /// `setTabLabelActionsAutoHide`: a tab's buttons show only while the pointer is over it.
    pub hide_actions: bool,
    /// `setAlphabeticalMode`.
    pub alphabetical: bool,
    /// Before the first tab of a single row. `IslandsTabPainter.firstTabOffset` by default.
    pub first_tab_offset: f32,
    /// Around the content.
    pub inner_insets: Edges<f32>,
    /// What shows without any tab.
    pub empty_text: Option<SharedString>,
    /// `setRequestFocusOnLastFocusedComponent`: the focus goes back to what had it in the tab before.
    pub focus_last: bool,
    /// Tab gives the focus to the selected tab's label, from where the arrow keys select others. IntelliJ does so for a screen reader.
    pub focusable_tabs: bool,
    /// `addNavigationGroup`: the menu of a tab ends with those that select the next and the previous one.
    pub navigation_menu: bool,
}

impl Default for JbTabsOptions {
    fn default() -> Self {
        Self {
            position: TabsPosition::Top,
            single_row: true,
            hide_tabs: false,
            show_border: true,
            side: SidePlacement::default(),
            draggable: false,
            hide_actions: false,
            alphabetical: false,
            first_tab_offset: crate::current_theme::editor_tabs::FIRST_TAB_OFFSET.into(),
            inner_insets: Edges::default(),
            empty_text: None,
            focus_last: false,
            focusable_tabs: false,
            navigation_menu: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum JbTabsEvent {
    /// `TabsListener.selectionChanged`.
    Selected { old: Option<SharedString>, new: Option<SharedString> },
    /// `TabsListener.tabRemoved`.
    Removed(SharedString),
    /// `TabsListener.tabsMoved`: a drag along the tabs has ended.
    Moved(SharedString),
    /// `UIUtil.isCloseClick`: a click with the middle button or ⇧. The tab stays, unless the owner removes it.
    CloseClicked(SharedString),
    /// `SIDE_TABS_SIZE_LIMIT_KEY`: how wide tabs at a side may be, after their divider was dragged there.
    SideLimit(f32),
    /// `TabInfo.DragOutDelegate`: a tab is dragged out of the tabs, now over a point of the window.
    DraggedOut { id: SharedString, at: Point<Pixels>, stage: DragOutStage },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragOutStage {
    Started,
    Moved,
    Finished,
    Cancelled,
}

type MakeMenu = Rc<dyn Fn(&SharedString, &mut Window, &mut App) -> Vec<MenuEntry>>;
type OnMenu = Rc<dyn Fn(&SharedString, &SharedString, &mut Window, &mut App)>;
type BeforeSelect = Rc<dyn Fn(&SharedString, bool, &mut Window, &mut App) -> bool>;

/// `JBTabsImpl`.
pub struct JbTabs {
    id: SharedString,
    options: JbTabsOptions,
    tabs: Vec<TabInfo>,
    title: Option<TabsTitle>,
    selected: Option<SharedString>,
    /// `tabbedPane`'s z-order: the tabs from the one on top down.
    stack: Vec<SharedString>,
    focus: FocusHandle,
    /// The selected tab's label.
    label_focus: FocusHandle,
    /// Around the content.
    page: FocusHandle,
    menu: Option<(MakeMenu, OnMenu)>,
    before_select: Option<BeforeSelect>,
    /// `JBTabsImpl.nestedTabs`, and the ones that these are in.
    nested: Vec<WeakEntity<JbTabs>>,
    outer: Option<WeakEntity<JbTabs>>,
    /// `TabSideSplitter.sideTabsLimit`.
    side_limit: f32,
    scroll: TabsScroll,
    handle: gpui::ScrollHandle,
    laid_out: Option<draw::LaidOut>,
    /// `tabLabelAtMouse`.
    hovered: Option<SharedString>,
    drag: Option<input::Drag>,
    dropping: Option<drop::Dropping>,
    /// A press with the middle button or ⇧.
    closing: Option<SharedString>,
    context_menu: ContextMenu,
    /// `popupInfo`: the tab with the menu.
    menu_tab: Option<SharedString>,
    /// The popup with the hidden tabs.
    list: Option<PopupWindow>,
    /// `Animator` of the alerts.
    blinking: Option<Task<()>>,
}

impl EventEmitter<JbTabsEvent> for JbTabs {}

impl gpui::Focusable for JbTabs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl JbTabs {
    pub fn new(id: impl Into<SharedString>, options: JbTabsOptions, cx: &mut Context<Self>) -> Self {
        Self {
            id: id.into(),
            options,
            tabs: vec![],
            title: None,
            selected: None,
            stack: vec![],
            focus: cx.focus_handle(),
            label_focus: cx.focus_handle().tab_stop(true),
            page: cx.focus_handle(),
            menu: None,
            before_select: None,
            nested: vec![],
            outer: None,
            side_limit: crate::current_theme::editor_tabs::SIDE_TABS_LIMIT.into(),
            scroll: TabsScroll::default(),
            handle: Default::default(),
            laid_out: None,
            hovered: None,
            drag: None,
            dropping: None,
            closing: None,
            context_menu: ContextMenu::default(),
            menu_tab: None,
            list: None,
            blinking: None,
        }
    }

    /// What has the focus while it is on a tab's label ([`JbTabsOptions::focusable_tabs`]).
    pub fn label_focus(&self) -> &FocusHandle {
        &self.label_focus
    }

    pub fn options(&self) -> &JbTabsOptions {
        &self.options
    }

    pub fn set_options(&mut self, change: impl FnOnce(&mut JbTabsOptions), cx: &mut Context<Self>) {
        change(&mut self.options);
        cx.notify();
    }

    /// `setTitleProducer`: an icon and a text before the tabs.
    pub fn set_title(&mut self, title: Option<TabsTitle>, cx: &mut Context<Self>) {
        self.title = title;
        cx.notify();
    }

    /// How wide tabs at a side may be (`SIDE_TABS_SIZE_LIMIT_KEY`).
    pub fn set_side_limit(&mut self, limit: f32, cx: &mut Context<Self>) {
        self.side_limit = limit;
        cx.notify();
    }

    fn drag_side_limit(&mut self, limit: f32, by: DividerMove, cx: &mut Context<Self>) {
        self.set_side_limit(limit, cx);
        if by != DividerMove::Dragged {
            cx.emit(JbTabsEvent::SideLimit(limit));
        }
    }

    /// `setPopupGroup`: the menu of a tab, and what its entries do, by the tab's id and the entry's.
    pub fn set_menu(
        &mut self,
        entries: impl Fn(&SharedString, &mut Window, &mut App) -> Vec<MenuEntry> + 'static,
        on_choose: impl Fn(&SharedString, &SharedString, &mut Window, &mut App) + 'static,
    ) {
        self.menu = Some((Rc::new(entries), Rc::new(on_choose)));
    }

    /// `setSelectionChangeHandler`: asked before a tab is selected, by its id and whether it is to get the focus. Unless it says
    /// yes, the selection stays, and the owner may [change it later](Self::change_selection).
    pub fn before_select(&mut self, handler: impl Fn(&SharedString, bool, &mut Window, &mut App) -> bool + 'static) {
        self.before_select = Some(Rc::new(handler));
    }

    /// `addNestedTabs`: tabs in the content of one of these. Selecting the next tab past their end goes on here.
    pub fn add_nested(&mut self, nested: &gpui::Entity<Self>, cx: &mut Context<Self>) {
        self.nested.push(nested.downgrade());
        let outer = cx.weak_entity();
        nested.update(cx, |nested, _| nested.outer = Some(outer));
    }

    pub fn tabs(&self) -> &[TabInfo] {
        &self.tabs
    }

    pub fn tab(&self, id: &str) -> Option<&TabInfo> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn selected(&self) -> Option<&SharedString> {
        self.selected.as_ref()
    }

    fn selected_tab(&self) -> Option<&TabInfo> {
        self.selected.as_ref().and_then(|id| self.tab(id))
    }

    /// `getVisibleInfos`: the tabs that show, in their order.
    fn shown(&self) -> Vec<usize> {
        let mut shown: Vec<_> = (0..self.tabs.len()).filter(|&index| !self.tabs[index].hidden).collect();
        if self.options.alphabetical {
            // `sortTabsAlphabetically`.
            let first = shown.iter().rposition(|&index| self.tabs[index].pinned).map_or(0, |last| last + 1);
            let (pinned, others) = shown.split_at_mut(first);
            for part in [pinned, others] {
                part.sort_by(|&a, &b| natural_compare(&self.tabs[a].text(), &self.tabs[b].text()));
            }
        }
        shown
    }

    /// `groupPinnedFirst`.
    fn keep_pinned_first(&mut self) {
        let shown: Vec<_> = (0..self.tabs.len()).filter(|&index| !self.tabs[index].hidden).collect();
        let pinned: Vec<_> = shown.iter().map(|&index| self.tabs[index].pinned).collect();
        for (first, second) in layout::pinned_first(&pinned) {
            self.tabs.swap(shown[first], shown[second]);
        }
    }

    /// `addTab`: at the end. The first one is selected.
    pub fn add(&mut self, tab: TabInfo, cx: &mut Context<Self>) {
        self.insert(self.tabs.len(), tab, cx);
    }

    pub fn insert(&mut self, index: usize, tab: TabInfo, cx: &mut Context<Self>) {
        let id = tab.id.clone();
        self.tabs.insert(index.min(self.tabs.len()), tab);
        self.keep_pinned_first();
        self.stack.push(id.clone());
        if self.selected.is_none() && self.tab(&id).is_some_and(|tab| !tab.hidden) {
            self.put_on_top(&id);
            self.selected = Some(id.clone());
            cx.emit(JbTabsEvent::Selected { old: None, new: Some(id) });
        }
        cx.notify();
    }

    fn put_on_top(&mut self, id: &SharedString) {
        self.stack.retain(|other| other != id);
        self.stack.insert(0, id.clone());
    }

    /// `removeTab`: the one before it is selected instead, else the one after it.
    pub fn remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else { return };
        let next = self.selected_instead(id);
        let is_focused = self.focus.contains_focused(window, cx);
        let tab = self.tabs.remove(index);
        self.stack.retain(|other| *other != tab.id);
        for kept in [&mut self.hovered, &mut self.closing, &mut self.menu_tab] {
            kept.take_if(|kept| *kept == tab.id);
        }
        match next.or_else(|| self.first_shown()) {
            Some(next) if self.selected.as_ref() == Some(&tab.id) => self.change_selection(&next, is_focused, window, cx),
            None => self.selected = None,
            Some(_) => {}
        }
        cx.emit(JbTabsEvent::Removed(tab.id));
        cx.notify();
    }

    /// `getToSelectOnRemoveOf`: the nearest one that can be selected, first looked for before a tab.
    fn selected_instead(&self, id: &str) -> Option<SharedString> {
        if self.selected.as_deref() != Some(id) {
            return None;
        }
        let shown = self.shown();
        let place = shown.iter().position(|&index| self.tabs[index].id == id)?;
        let mut others = shown[..place].iter().rev().chain(&shown[place + 1..]);
        others.find(|&&index| self.tabs[index].enabled).map(|&index| self.tabs[index].id.clone())
    }

    /// `getSelectedInfo` without one of its own.
    fn first_shown(&self) -> Option<SharedString> {
        self.tabs.iter().find(|tab| !tab.hidden).map(|tab| tab.id.clone())
    }

    /// Changes a tab. Instead of one that is hidden by it the first one is selected (`updateHiding`), and instead of one that is disabled
    /// the nearest (`updateEnabling`).
    pub fn update_tab(&mut self, id: &str, change: impl FnOnce(TabInfo) -> TabInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else { return };
        let instead = self.selected_instead(id);
        let tab = change(self.tabs[index].clone());
        let (hidden, enabled) = (tab.hidden, tab.enabled);
        self.tabs[index] = tab;
        self.keep_pinned_first();
        let is_selected = self.selected.as_deref().is_none_or(|selected| selected == id);
        let next = match (hidden, enabled) {
            _ if !is_selected => None,
            (true, _) => self.first_shown(),
            (false, true) => self.selected.clone().or_else(|| self.first_shown()),
            (false, false) => instead,
        };
        if let Some(next) = next {
            self.change_selection(&next, self.focus.contains_focused(window, cx), window, cx);
        } else if is_selected && hidden {
            self.selected = None;
        }
        cx.notify();
    }

    /// `sortTabs`.
    pub fn sort_by(&mut self, compare: impl FnMut(&TabInfo, &TabInfo) -> std::cmp::Ordering, cx: &mut Context<Self>) {
        self.tabs.sort_by(compare);
        self.keep_pinned_first();
        cx.notify();
    }

    /// Selects a tab, unless what was [asked before](Self::before_select) says no.
    pub fn select(&mut self, id: &str, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tab(id).map(|tab| tab.id.clone()) else { return };
        // `doSetSelected`: the pointer doesn't keep it out of view.
        self.scroll.inside = false;
        if self.before_select.clone().is_none_or(|ask| ask(&id, focus, window, cx)) {
            self.change_selection(&id, focus, window, cx);
        }
    }

    /// `executeSelectionChange`.
    pub fn change_selection(&mut self, id: &str, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tab(id).map(|tab| tab.id.clone()) else { return };
        let is_page_focused = self.page.contains_focused(window, cx);
        if self.selected.as_ref() == Some(&id) {
            if focus && !is_page_focused {
                self.focus_content(window, cx);
            }
            return;
        }
        if is_page_focused && let Some(index) = self.selected.as_ref().and_then(|id| self.index_of(id)) {
            self.tabs[index].last_focus = window.focused(cx).map(|focused| focused.downgrade());
        }
        self.put_on_top(&id);
        let old = self.selected.replace(id.clone());
        cx.emit(JbTabsEvent::Selected { old, new: Some(id) });
        cx.notify();
        if focus {
            self.focus_content(window, cx);
        }
    }

    /// `requestFocusLater`: once the selected tab's content is there, to what it prefers.
    fn focus_content(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |tabs, window, cx| {
            let Some(tab) = tabs.selected_tab() else { return };
            let last = tab.last_focus.as_ref().and_then(|last| last.upgrade()).filter(|_| tabs.options.focus_last);
            match last.or(tab.focus.clone()) {
                Some(focus) => window.focus(&focus, cx),
                None => crate::tabbed_pane::pass_focus_to_page(&tabs.focus, &tabs.page, window, cx),
            }
        });
    }

    /// `findEnabledForward` and `findEnabledBackward`: the next tab that can be selected, around the ends.
    fn next_from(&self, forward: bool) -> Option<SharedString> {
        let shown = self.shown();
        let place = shown.iter().position(|&index| Some(&self.tabs[index].id) == self.selected.as_ref())?;
        let count = shown.len();
        let mut others = (1..count).map(|by| shown[(place + if forward { by } else { count - by }) % count]);
        others.find(|&index| self.tabs[index].enabled).map(|index| self.tabs[index].id.clone())
    }

    /// `isNavigatable`.
    fn is_navigatable(&self) -> bool {
        self.selected.is_some() && self.tabs.iter().filter(|tab| !tab.hidden).count() > 1
    }

    /// `SelectNextAction` and `SelectPreviousAction`: past the end of tabs in others they select one of those. Returns whether there
    /// was any to select.
    pub fn select_next(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let shown = self.shown();
        let edge = if forward { shown.last() } else { shown.first() };
        let is_at_edge = edge.is_none_or(|&edge| Some(&self.tabs[edge].id) == self.selected.as_ref());
        if !self.is_navigatable() || is_at_edge {
            let outer = self.outer.as_ref().and_then(|outer| outer.upgrade());
            if let Some(outer) = outer.filter(|outer| outer.read(cx).has_navigatable(cx)) {
                // Those may select one of these in turn.
                window.defer(cx, move |window, cx| {
                    outer.update(cx, |outer, cx| outer.select_next(forward, window, cx));
                });
                return true;
            }
        }
        if !self.is_navigatable() {
            return false;
        }
        let Some(next) = self.next_from(forward) else { return true };
        self.select_with_nested(&next, forward, window, cx);
        true
    }

    /// Whether these or the ones around them have a tab to go to.
    fn has_navigatable(&self, cx: &App) -> bool {
        let outer = || self.outer.as_ref().and_then(|outer| outer.upgrade());
        self.is_navigatable() || outer().is_some_and(|outer| outer.read(cx).has_navigatable(cx))
    }

    /// Selects a tab, and in tabs that are in it the first one, or the last.
    fn select_with_nested(&mut self, id: &SharedString, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        let last_focus = self.tab(id).and_then(|tab| tab.last_focus.as_ref()?.upgrade());
        self.select(id, true, window, cx);
        self.nested.retain(|nested| nested.upgrade().is_some());
        for nested in self.nested.iter().filter_map(|nested| nested.upgrade()).collect::<Vec<_>>() {
            nested.update(cx, |nested, cx| {
                let shown = nested.shown();
                let edge = if first { shown.first() } else { shown.last() };
                if last_focus.as_ref().is_none_or(|last| nested.focus.contains(last, window))
                    && nested.is_navigatable()
                    && let Some(id) = edge.map(|&index| nested.tabs[index].id.clone())
                {
                    nested.select_with_nested(&id, first, window, cx);
                }
            });
        }
    }

    /// `fireAlert`: a mark at a tab blinks, and stays until [`stop_alert`](Self::stop_alert).
    pub fn fire_alert(&mut self, id: &str, cx: &mut Context<Self>) {
        /// Two frames in 500 ms.
        const FRAME: Duration = Duration::from_millis(250);
        let Some(index) = self.index_of(id) else { return };
        let alert = &mut self.tabs[index].alert;
        match alert {
            Some(alert) => alert.repeat(),
            None => *alert = Some(Alert::new()),
        }
        cx.notify();
        if self.blinking.is_some() {
            return;
        }
        self.blinking = Some(cx.spawn(async move |tabs, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let go_on = tabs.update(cx, |tabs, cx| {
                    tabs.tabs.iter_mut().filter_map(|tab| tab.alert.as_mut()).for_each(Alert::tick);
                    cx.notify();
                    let go_on = tabs.tabs.iter().any(|tab| tab.alert.is_some_and(|alert| alert.is_blinking()));
                    if !go_on {
                        tabs.blinking = None;
                    }
                    go_on
                });
                if !go_on.unwrap_or_default() {
                    return;
                }
            }
        }));
    }

    /// `stopAlerting`.
    pub fn stop_alert(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.index_of(id) {
            self.tabs[index].alert = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
#[path = "jb_tabs/tests.rs"]
mod tests;
