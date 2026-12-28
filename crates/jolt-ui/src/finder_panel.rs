// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/FinderRecursivePanel.java.

//! Lists side by side, each showing what is in the item chosen in the one before (`FinderRecursivePanel`): a list at the left, and
//! at the right what belongs to its item, which may be such a panel again.
//!
//! The left and right arrow keys go between the lists, typing filters one, and Enter or a double click opens an item.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyView, App, Context, Entity, FocusHandle, Focusable, Hsla, IntoElement, Render, SharedString, Task, WeakEntity, Window, div, px,
};

use crate::ActiveTheme as _;
use crate::colored_text::{ColoredCell, Fragment, ICON_TEXT_GAP};
use crate::current_theme::tree;
use crate::jb_list::{JbList, ListMenuRequested, ListRow, ListSelectionChanged, RowColors, RowDoubleClicked};
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use crate::splitter::{DIVIDER_WIDTH, Splitter};

/// `UIUtil.LIST_FIXED_CELL_HEIGHT`.
const FIXED_CELL_HEIGHT: f32 = 20.;
/// `getFirstComponentPreferredSize`.
const PREFERRED_LIST_WIDTH: f32 = 200.;
/// `UIUtil.getListCellHPadding`: a `ColoredListCellRenderer`'s ipad at the sides.
const CELL_PADDING: f32 = 7.;
/// The width of `AllIcons.Icons.Ide.NextStep`.
const NEXT_STEP_SIZE: f32 = 12.;
const ITEM_ICON_SIZE: f32 = 16.;
/// An empty `JPanel`'s minimum width, by its `FlowLayout`'s gaps.
const EMPTY_PANEL_WIDTH: f32 = 10.;
/// The delay of `myMergingUpdateQueue`.
const UPDATE_DELAY: Duration = Duration::from_millis(100);

const BUNDLE: &str = "messages.IdeBundle";
const PREVIOUS: &str = "FinderPanel.Previous";
const NEXT: &str = "FinderPanel.Next";
const EDIT: &str = "FinderPanel.Edit";

/// An item of a list.
#[derive(Clone, Default)]
pub struct FinderItem {
    /// What makes it the same item once the list is filled anew (`equals`).
    pub id: SharedString,
    pub text: SharedString,
    pub icon: Option<SharedString>,
    /// What its icon says under the mouse (`IconWithToolTip`).
    pub icon_tooltip: Option<SharedString>,
    /// `getItemTooltipText`.
    pub tooltip: Option<SharedString>,
    /// The color of the item's file (`getContainingFile`), where it isn't the list's.
    pub background: Option<Hsla>,
    /// Whether an arrow says that there is more in it.
    pub has_children: bool,
}

/// What is at the right of a list (`createRightComponent`).
pub enum FinderPart {
    /// Another list, of what is in the item.
    List(Rc<dyn FinderSource>),
    /// A component and the least width it takes.
    Component(AnyView, f32),
    Empty,
}

/// What a list is of (what a subclass of `FinderRecursivePanel` says).
pub trait FinderSource: 'static {
    /// The items (`getListItems`), which may take a while to find.
    fn items(&self, cx: &mut App) -> Task<Vec<FinderItem>>;

    /// What belongs to `item`, once it is chosen.
    fn right_component(&self, item: &FinderItem, window: &mut Window, cx: &mut App) -> FinderPart {
        let _ = (item, window, cx);
        FinderPart::Empty
    }

    fn is_editable(&self, item: &FinderItem) -> bool {
        let _ = item;
        true
    }

    /// Opens an item (`performEditAction`).
    fn edit(&self, item: &FinderItem, window: &mut Window, cx: &mut App) {
        let _ = (item, window, cx);
    }

    /// More in the lists' menus (`getCustomListActions`).
    fn actions(&self, item: Option<&FinderItem>, cx: &App) -> Vec<MenuEntry> {
        let _ = (item, cx);
        Vec::new()
    }

    /// Does one of those.
    fn perform(&self, action: &str, item: Option<&FinderItem>, window: &mut Window, cx: &mut App) {
        let _ = (action, item, window, cx);
    }

    /// Changes how a row looks (`doCustomizeCellRenderer`).
    fn customize(&self, cell: ColoredCell, item: &FinderItem, row: &ListRow, cx: &App) -> ColoredCell {
        let _ = (item, row, cx);
        cell
    }

    /// How high the rows are where they aren't the usual 20 (`hasFixedSizeListElements`): at least as high as a list's.
    fn row_height(&self, cx: &App) -> Option<f32> {
        let _ = cx;
        None
    }

    /// The height of one of those rows, where they differ.
    fn item_height(&self, item: &FinderItem, cx: &App) -> Option<f32> {
        let _ = item;
        self.row_height(cx)
    }

    /// The list's width till the user moves its divider.
    fn preferred_width(&self) -> f32 {
        PREFERRED_LIST_WIDTH
    }
}

/// Remembers where the user has put the dividers, by how many lists are before theirs (`setAndLoadSplitterProportionKey`).
#[derive(Clone)]
pub struct Proportions {
    pub load: Rc<dyn Fn(usize, &App) -> Option<f32>>,
    pub save: Rc<dyn Fn(usize, f32, &mut App)>,
}

/// What shows at the right.
enum Child {
    List(Entity<FinderPanel>),
    Component(AnyView, f32),
    Empty,
    /// `createDefaultRightComponent`.
    NothingSelected,
}

pub struct FinderPanel {
    source: Rc<dyn FinderSource>,
    parent: Option<WeakEntity<FinderPanel>>,
    /// How many lists are before this one (`getIndex`).
    index: usize,
    items: Rc<RefCell<Vec<FinderItem>>>,
    list: Entity<JbList>,
    child: Child,
    /// The list's part of the width, none before it is first laid out.
    proportion: Option<f32>,
    proportions: Option<Proportions>,
    menu: ContextMenu,
    update: Option<Task<()>>,
    _subscriptions: [gpui::Subscription; 3],
}

impl Focusable for FinderPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.list.read(cx).focus_handle(cx)
    }
}

/// `UIUtil.updateListRowHeight`: rows that aren't of the usual height are at least as high as a list's.
fn row_height(source: &dyn FinderSource, item: &FinderItem, cx: &App) -> f32 {
    let least = crate::current_theme::list::row_height(cx.theme()).into();
    let height = source.row_height(cx).map(|height| source.item_height(item, cx).unwrap_or(height));
    height.map_or(FIXED_CELL_HEIGHT, |height| height.max(least))
}

/// `MyListCellRenderer`'s cell, without the arrow.
fn cell(source: &dyn FinderSource, item: &FinderItem, row: &ListRow, cx: &App) -> ColoredCell {
    let color = tree::foreground(cx.theme());
    let color = if row.is_selected && row.is_focused { crate::jb_list::list_selection_foreground(cx.theme()) } else { color };
    let cell = ColoredCell::new(row_height(source, item, cx)).ipad(CELL_PADDING, CELL_PADDING);
    let cell = item.icon.clone().into_iter().fold(cell, ColoredCell::icon);
    source.customize(cell.append(Fragment::new(item.text.clone(), color)), item, row, cx)
}

impl FinderPanel {
    pub fn new(source: Rc<dyn FinderSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::make(source, None, 0, None, window, cx)
    }

    /// The same with dividers that stay where the user has put them.
    pub fn remembering(source: Rc<dyn FinderSource>, proportions: Proportions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::make(source, None, 0, Some(proportions), window, cx)
    }

    fn make(
        source: Rc<dyn FinderSource>,
        parent: Option<WeakEntity<FinderPanel>>,
        index: usize,
        proportions: Option<Proportions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = Rc::new(RefCell::new(Vec::new()));
        let list = Self::create_list(source.clone(), items.clone(), cx);
        let subscriptions = [
            cx.subscribe_in(&list, window, |this, _, _: &ListSelectionChanged, window, cx| this.create_right_component(window, cx)),
            cx.subscribe_in(&list, window, |this, _, _: &RowDoubleClicked, window, cx| this.edit(window, cx)),
            cx.subscribe_in(&list, window, |this, _, event: &ListMenuRequested, window, cx| this.show_menu(event.0, window, cx)),
        ];
        let mut this = Self {
            source,
            parent,
            index,
            items,
            list,
            child: Child::NothingSelected,
            proportion: proportions.as_ref().and_then(|kept| (kept.load)(index, cx)).filter(|&proportion| proportion > 0.),
            proportions,
            menu: ContextMenu::default(),
            update: None,
            _subscriptions: subscriptions,
        };
        this.update(window, cx);
        this
    }

    fn create_list(source: Rc<dyn FinderSource>, items: Rc<RefCell<Vec<FinderItem>>>, cx: &mut Context<Self>) -> Entity<JbList> {
        let panel = cx.weak_entity();
        cx.new(|cx| {
            let (drawn, shown) = (items.clone(), source.clone());
            let renderer = move |row: &ListRow, _: &mut Window, cx: &mut App| {
                let Some(item) = drawn.borrow().get(row.item).cloned() else { return crate::tree::paint_nothing() };
                let cell = cell(&*shown, &item, row, cx);
                let icon = if cx.theme().is_dark() { "icons/ide/nextStepInverted.svg" } else { "icons/ide/nextStep.svg" };
                let height = px(row_height(&*shown, &item, cx));
                let painter: crate::tree::CellPainter = Rc::new(move |_, _| {
                    let cell = div().flex_1().min_w_0().h(height).overflow_hidden().child(cell.clone());
                    let row = div().size_full().flex().items_center().child(cell);
                    let arrow = item.has_children.then(|| div().flex_none().child(crate::icon(icon).size(px(NEXT_STEP_SIZE))));
                    row.children(arrow).into_any_element()
                });
                painter
            };
            let named = items.clone();
            let own_height = source.row_height(cx);
            let list = JbList::new(0, own_height.unwrap_or(FIXED_CELL_HEIGHT), renderer, cx);
            let mut list = if own_height.is_none() { list.with_fixed_height() } else { list }
                .with_default_border()
                .with_scrolling_actions(false, cx)
                .with_filter(move |item| named.borrow().get(item).map(|item| item.text.to_string()).unwrap_or_default(), cx)
                .on_key(move |stroke, _, window, cx| {
                    let taken = panel.update(cx, |panel, cx| !stroke.modifiers.modified() && panel.key(&stroke.key, window, cx));
                    taken.unwrap_or(false)
                });
            if own_height.is_some() {
                let (source, items) = (source.clone(), items.clone());
                list.set_row_heights(move |item, cx| items.borrow().get(item).map_or(0., |item| row_height(&*source, item, cx)));
            }
            let colored = items.clone();
            list.set_row_colors(move |row, cx| RowColors {
                background: Some(
                    colored.borrow().get(row.item).and_then(|item| item.background).unwrap_or_else(|| tree::background(cx.theme())),
                ),
                selection: Some(tree::selection_background(cx.theme(), row.is_focused)),
            });
            let measured = items.clone();
            list.set_cell_width(move |row, window, cx| {
                let Some(item) = measured.borrow().get(row.item).cloned() else { return 0. };
                let arrow = if item.has_children { NEXT_STEP_SIZE } else { 0. };
                cell(&*source, &item, row, cx).preferred_width(window, cx) + arrow
            });
            list.set_tooltips(move |item, x, _| {
                let items = items.borrow();
                let item = items.get(item)?;
                // `SimpleColoredComponent.findFragmentAt`.
                let is_on_icon = item.icon.is_some() && x < ITEM_ICON_SIZE + ICON_TEXT_GAP;
                item.icon_tooltip.clone().filter(|_| is_on_icon).or_else(|| item.tooltip.clone())
            });
            list.set_popup_menu(true);
            list
        })
    }

    pub fn list(&self) -> &Entity<JbList> {
        &self.list
    }

    /// The panel at the right, if there is one.
    pub fn child(&self) -> Option<&Entity<FinderPanel>> {
        match &self.child {
            Child::List(panel) => Some(panel),
            _ => None,
        }
    }

    /// `getSelectedValue`.
    pub fn selected(&self, cx: &App) -> Option<FinderItem> {
        let item = self.list.read(cx).selected_items().first().copied()?;
        self.items.borrow().get(item).cloned()
    }

    pub fn select(&mut self, item: usize, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.select(Some(item), cx));
    }

    /// Asks for the items anew (`updatePanel`). The one chosen stays chosen, and so do those in the lists after it.
    pub fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.set_busy(true, cx));
        self.update = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UPDATE_DELAY).await;
            let Ok(items) = this.update(cx, |this, cx| this.source.clone().items(cx)) else { return };
            let items = items.await;
            this.update_in(cx, |this, window, cx| {
                this.list.update(cx, |list, cx| list.set_busy(false, cx));
                this.update_list(items, window, cx);
            })
            .ok();
        }));
    }

    fn update_list(&mut self, items: Vec<FinderItem>, window: &mut Window, cx: &mut Context<Self>) {
        let (before, row) = (self.selected(cx), self.list.read(cx).selected());
        // `mergeListItems`.
        let selected = before.as_ref().and_then(|before| items.iter().position(|item| item.id == before.id));
        let count = items.len();
        self.items.replace(items);
        self.list.update(cx, |list, cx| list.replace_items(count, selected, cx));
        let rows = self.list.read(cx).row_count();
        if rows == 0 {
            self.create_right_component(window, cx);
        } else if self.list.read(cx).selected().is_none() {
            // The item in the place of the one that is gone.
            if let Some(row) = row {
                self.list.update(cx, |list, cx| list.select(Some(if rows > row { row } else { 0 }), cx));
            }
        } else if let Child::List(child) = &self.child {
            child.update(cx, |child, cx| child.update(window, cx));
        }
        cx.notify();
    }

    fn create_right_component(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.child = match self.selected(cx) {
            None => Child::NothingSelected,
            Some(item) => match self.source.clone().right_component(&item, window, cx) {
                FinderPart::Empty => Child::Empty,
                FinderPart::Component(view, width) => Child::Component(view, width),
                FinderPart::List(source) => {
                    let (parent, index, proportions) = (cx.weak_entity(), self.index + 1, self.proportions.clone());
                    Child::List(cx.new(|cx| Self::make(source, Some(parent), index, proportions, window, cx)))
                }
            },
        };
        cx.notify();
    }

    /// The panel at the right that the next key goes to.
    fn next_panel(&self, cx: &App) -> Option<Entity<FinderPanel>> {
        self.child().filter(|_| self.selected(cx).is_some_and(|item| item.has_children)).cloned()
    }

    fn editable_item(&self, cx: &App) -> Option<FinderItem> {
        self.selected(cx).filter(|item| self.source.is_editable(item))
    }

    /// The shortcuts of `installListActions`. Returns whether one has taken the key.
    fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match key {
            "left" => self.go_to_previous(window, cx),
            "right" => self.go_to_next(window, cx),
            "enter" => {
                let is_editable = self.editable_item(cx).is_some();
                self.edit(window, cx);
                is_editable
            }
            _ => false,
        }
    }

    /// `handleGotoPrevious` of the panel before. Returns whether there is one.
    pub fn go_to_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(parent) = self.parent.as_ref().and_then(WeakEntity::upgrade) else { return false };
        // The parent isn't in an update: its list's keys come to this panel.
        window.focus(&parent.focus_handle(cx), cx);
        true
    }

    /// `handleGotoNext` of the panel after. Returns whether there is one.
    pub fn go_to_next(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(next) = self.next_panel(cx) else { return false };
        let list = next.read(cx).list.clone();
        list.update(cx, |list, cx| {
            if list.row_count() > 0 && list.selected().is_none() {
                list.select(Some(0), cx);
            }
        });
        window.focus(&list.focus_handle(cx), cx);
        true
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.editable_item(cx) {
            self.source.clone().edit(&item, window, cx);
        }
    }

    fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let item = |id: &'static str, key: &str, text: &'static str, icon: &'static str, shortcut: &'static str, enabled: bool| {
            let text = ActionTexts::message(BUNDLE, &format!("action.FinderRecursivePanel.text.{key}"), &[], cx).unwrap_or(text.into());
            MenuEntry::Item(MenuItem {
                icon: MenuIcon::Path(icon.into()),
                shortcut: Some(crate::keymap_text::shortcut_text(&[(false, false, false, false, shortcut)]).into()),
                enabled,
                ..MenuItem::new(id, text)
            })
        };
        let mut entries = vec![
            item(PREVIOUS, "previous", "Previous", "expui/general/left.svg", "left", self.parent.is_some()),
            item(NEXT, "next", "Next", "expui/general/right.svg", "right", self.next_panel(cx).is_some()),
            MenuEntry::Separator,
            // `ActionMenuItem.firstShortcutText`: shown, though Enter still chooses the selected entry.
            item(EDIT, "edit", "Edit", "expui/general/edit.svg", "enter", self.editable_item(cx).is_some()),
        ];
        let more = self.source.actions(self.selected(cx).as_ref(), cx);
        if !more.is_empty() {
            entries.push(MenuEntry::Separator);
            entries.extend(more);
        }
        entries
    }

    /// Shows its list's menu.
    pub fn show_menu(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = crate::popup_menu::shown_icons(self.menu_entries(cx), cx);
        let chosen = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match &*id {
            PREVIOUS => _ = this.go_to_previous(window, cx),
            NEXT => _ = this.go_to_next(window, cx),
            EDIT => this.edit(window, cx),
            action => {
                let item = this.selected(cx);
                this.source.clone().perform(action, item.as_ref(), window, cx);
            }
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    /// The least width of what is at the right, and of all of it (`Splitter.getMinimumSize`).
    fn least_width(&self, cx: &App) -> (f32, f32) {
        let right = match &self.child {
            Child::List(panel) => panel.read(cx).least_width(cx).1,
            Child::Component(_, width) => *width,
            Child::Empty | Child::NothingSelected => EMPTY_PANEL_WIDTH,
        };
        (right, JbList::scroll_pane_minimum_size().0 + DIVIDER_WIDTH + right)
    }

    fn set_proportion(&mut self, proportion: f32, cx: &mut App) {
        self.proportion = Some(proportion);
        if let Some(proportions) = &self.proportions {
            (proportions.save)(self.index, proportion, cx);
        }
    }

    fn render_at_size(&mut self, size: gpui::Size<gpui::Pixels>, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // `doLayout`: at first the list has its own width, if there is as much room.
        let proportion = self.source.preferred_width() / (f32::from(size.width) - DIVIDER_WIDTH);
        if self.proportion.is_none() && proportion > 0. && proportion < 1. {
            self.set_proportion(proportion, cx);
        }
        let right = match &self.child {
            Child::List(panel) => panel.clone().into_any_element(),
            Child::Component(view, _) => view.clone().into_any_element(),
            Child::Empty => gpui::Empty.into_any_element(),
            Child::NothingSelected => {
                let text = ActionTexts::message(BUNDLE, "empty.text.nothing.selected", &[], cx).unwrap_or("Nothing selected".into());
                let status = move |size: gpui::Size<gpui::Pixels>, window: &mut Window, cx: &mut App| {
                    crate::status_text::status_text(text.clone(), size.map(f32::from), true, window, cx)
                };
                div().relative().size_full().child(crate::size_aware(status)).into_any_element()
            }
        };
        let this = cx.weak_entity();
        let moved = move |proportion: f32, cx: &mut App| {
            _ = this.update(cx, |this, cx| {
                this.set_proportion(proportion, cx);
                cx.notify();
            });
        };
        Splitter::new("finder-panel", false, self.proportion.unwrap_or(0.), self.list.clone(), right)
            .minimum_sizes(JbList::scroll_pane_minimum_size().0, self.least_width(cx).0)
            .on_dragged(moved.clone())
            .on_moved(moved)
    }
}

impl Render for FinderPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = crate::size_aware(cx.processor(Self::render_at_size));
        div().relative().size_full().child(panel).children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, point};

    type Names = Rc<RefCell<Vec<&'static str>>>;

    /// A folder: the names in the top one can change, `src/` has two files, the others nothing.
    struct Folder {
        path: SharedString,
        top: Names,
        opened: Names,
    }

    impl FinderSource for Folder {
        fn items(&self, _: &mut App) -> Task<Vec<FinderItem>> {
            let names = match &*self.path {
                "" => self.top.borrow().clone(),
                "src/" => vec!["lib.rs", "main.rs"],
                _ => vec![],
            };
            let item = |name: &'static str| FinderItem {
                id: name.into(),
                text: name.trim_end_matches('/').into(),
                icon: Some("expui/nodes/folder.svg".into()),
                icon_tooltip: Some("Folder".into()),
                tooltip: Some(format!("The file {name}").into()),
                has_children: name.ends_with('/'),
                ..Default::default()
            };
            Task::ready(names.into_iter().map(item).collect())
        }

        fn right_component(&self, item: &FinderItem, _: &mut Window, _: &mut App) -> FinderPart {
            if !item.has_children {
                return FinderPart::Empty;
            }
            let path = format!("{}{}", self.path, item.id).into();
            FinderPart::List(Rc::new(Self { path, top: self.top.clone(), opened: self.opened.clone() }))
        }

        fn is_editable(&self, item: &FinderItem) -> bool {
            &*item.id != "docs/"
        }

        fn edit(&self, item: &FinderItem, _: &mut Window, _: &mut App) {
            let name = if &*item.id == "lib.rs" { "lib.rs" } else { "another" };
            self.opened.borrow_mut().push(name);
        }
    }

    struct Shown {
        panel: Entity<FinderPanel>,
        top: Names,
        opened: Names,
        kept: Rc<RefCell<Vec<(usize, f32)>>>,
    }

    fn shown(cx: &mut TestAppContext) -> (Shown, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::jb_list::bind_keys(cx);
        });
        let (top, opened, kept) = (Names::default(), Names::default(), Rc::new(RefCell::new(Vec::new())));
        top.replace(vec!["src/", "docs/", "Cargo.toml"]);
        let source = Rc::new(Folder { path: "".into(), top: top.clone(), opened: opened.clone() });
        let saved = kept.clone();
        let proportions = Proportions {
            load: Rc::new(|index, _| (index == 1).then_some(0.25)),
            save: Rc::new(move |index, proportion, _| saved.borrow_mut().push((index, proportion))),
        };
        let (panel, cx) = cx.add_window_view(|window, cx| FinderPanel::remembering(source, proportions, window, cx));
        cx.simulate_resize(gpui::size(px(701.), px(180.)));
        let mut cx = cx.clone();
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&panel.focus_handle(cx), cx);
        });
        settle(&mut cx);
        (Shown { panel, top, opened, kept }, cx)
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.advance_clock(UPDATE_DELAY);
        }
        cx.run_until_parked();
    }

    /// The chosen item of each list, and which list has the focus.
    fn state(shown: &Shown, cx: &mut VisualTestContext) -> (Vec<String>, Option<usize>) {
        cx.update(|window, cx| {
            let (mut chosen, mut focused, mut next) = (Vec::new(), None, Some(shown.panel.clone()));
            while let Some(panel) = next {
                if panel.focus_handle(cx).is_focused(window) {
                    focused = Some(chosen.len());
                }
                chosen.push(panel.read(cx).selected(cx).map(|item| item.id.to_string()).unwrap_or_default());
                next = panel.read(cx).child().cloned();
            }
            (chosen, focused)
        })
    }

    fn state_of(chosen: &[&str], focused: usize) -> (Vec<String>, Option<usize>) {
        (chosen.iter().map(|&id| id.to_owned()).collect(), Some(focused))
    }

    #[gpui::test]
    fn the_arrow_keys_go_between_the_lists(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        // Nothing is chosen at first, and there is nothing to go to.
        assert_eq!(state(&shown, cx), state_of(&[""], 0));
        cx.simulate_keystrokes("right enter");
        settle(cx);
        assert_eq!(state(&shown, cx), state_of(&[""], 0));
        assert!(shown.opened.borrow().is_empty());
        cx.simulate_keystrokes("down");
        settle(cx);
        assert_eq!(state(&shown, cx), state_of(&["src/", ""], 0));
        cx.simulate_keystrokes("right");
        settle(cx);
        assert_eq!(state(&shown, cx), state_of(&["src/", "lib.rs"], 1));
        cx.simulate_keystrokes("enter");
        assert_eq!(*shown.opened.borrow(), ["lib.rs"]);
        // A file has nothing after it, and the first list nothing before it.
        cx.simulate_keystrokes("right");
        assert_eq!(state(&shown, cx), state_of(&["src/", "lib.rs"], 1));
        cx.simulate_keystrokes("left left");
        assert_eq!(state(&shown, cx), state_of(&["src/", "lib.rs"], 0));
        // An empty list takes the focus.
        cx.simulate_keystrokes("down");
        settle(cx);
        cx.simulate_keystrokes("right");
        assert_eq!(state(&shown, cx), state_of(&["docs/", ""], 1));
    }

    #[gpui::test]
    fn an_update_keeps_what_is_chosen(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("down");
        settle(cx);
        cx.simulate_keystrokes("right");
        settle(cx);
        let child = shown.panel.read_with(cx, |panel, _| panel.child().expect("a list").entity_id());
        let update = |names: &[&'static str], cx: &mut VisualTestContext| {
            shown.top.replace(names.to_vec());
            shown.panel.update_in(cx, |panel, window, cx| panel.update(window, cx));
            assert!(shown.panel.read_with(cx, |panel, cx| panel.list.read(cx).is_busy()));
            settle(cx);
            assert!(!shown.panel.read_with(cx, |panel, cx| panel.list.read(cx).is_busy()));
        };
        update(&["build/", "docs/", "src/"], cx);
        assert_eq!(state(&shown, cx), state_of(&["src/", "lib.rs"], 1));
        assert_eq!(shown.panel.read_with(cx, |panel, _| panel.child().expect("a list").entity_id()), child);
        // What is gone gives way to what is in its place, or to the first.
        shown.panel.update(cx, |panel, cx| panel.select(1, cx));
        settle(cx);
        update(&["build/", "src/", "tests/"], cx);
        assert_eq!(state(&shown, cx).0[0], "src/");
        shown.panel.update(cx, |panel, cx| panel.select(2, cx));
        settle(cx);
        update(&["build/", "src/"], cx);
        assert_eq!(state(&shown, cx).0[0], "build/");
        update(&[], cx);
        assert_eq!(state(&shown, cx).0, [""]);
    }

    #[gpui::test]
    fn a_right_click_asks_for_the_menu_alone(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        let entries = |cx: &mut VisualTestContext| {
            let entries = shown.panel.read_with(cx, |panel, cx| panel.menu_entries(cx));
            let items = entries.into_iter().filter_map(|entry| match entry {
                MenuEntry::Item(item) => Some((item.text.to_string(), item.enabled)),
                _ => None,
            });
            items.collect::<Vec<_>>()
        };
        let texts = |next, edit| [("Previous", false), ("Next", next), ("Edit", edit)].map(|(text, on)| (text.to_owned(), on));
        assert_eq!(entries(cx), texts(false, false));
        cx.simulate_keystrokes("down");
        settle(cx);
        assert_eq!(entries(cx), texts(true, true));
        cx.simulate_keystrokes("down");
        settle(cx);
        assert_eq!(entries(cx), texts(true, false));
        cx.simulate_mouse_down(point(px(60.), px(55.)), gpui::MouseButton::Right, Default::default());
        cx.simulate_mouse_up(point(px(60.), px(55.)), gpui::MouseButton::Right, Default::default());
        cx.run_until_parked_with_frame();
        assert_eq!(state(&shown, cx).0[0], "docs/");
        assert!(shown.panel.read_with(cx, |panel, _| panel.menu.is_open()));
        // In a window of its own.
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    }

    #[gpui::test]
    fn a_list_is_200_wide_until_its_divider_is_moved(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        // The window was 1920 wide at first, and keeps the proportion as it gets narrower.
        assert_eq!(*shown.kept.borrow(), [(0, 200. / 1919.)]);
        cx.simulate_keystrokes("down");
        settle(cx);
        // The second one's is remembered.
        let second = shown.panel.read_with(cx, |panel, cx| panel.child().expect("a list").read(cx).proportion);
        assert_eq!(second, Some(0.25));
        cx.simulate_mouse_down(point(px(73.), px(90.)), gpui::MouseButton::Left, Default::default());
        for x in [250., 350.] {
            cx.simulate_mouse_move(point(px(x), px(90.)), gpui::MouseButton::Left, Default::default());
        }
        cx.simulate_mouse_up(point(px(350.), px(90.)), gpui::MouseButton::Left, Default::default());
        let last = *shown.kept.borrow().last().expect("a proportion");
        assert!(last.0 == 0 && (last.1 - 0.5).abs() < 0.01, "{last:?}");
    }
}
