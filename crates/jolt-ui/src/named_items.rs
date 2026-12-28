// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/openapi/ui/NamedItemsListEditor.java.

//! An editor of items with names (`NamedItemsListEditor`): a list of them with buttons to add, delete and copy one, and the page of the
//! selected one beside it, where it is renamed too.

use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, Subscription,
    Window,
};

use crate::input_dialog::InputDialogOptions;
use crate::master_details::{DELETE_KEY, MasterAction, MasterDetails, MasterDetailsEvent, MasterNode};
use crate::named_page::{NamedPage, Renamed};
use crate::popup_menu::ActionTexts;

/// `CommonShortcuts.getInsertKeystroke`.
const ADD_KEY: &str = if cfg!(target_os = "macos") { "ctrl-n" } else { "insert" };
const COPY_KEY: &str = "ctrl-d";

/// An item of the list (`Namer`, `Cloner`).
pub trait NamedItem: Clone + PartialEq + 'static {
    fn name(&self) -> String;
    fn set_name(&mut self, name: String);

    fn can_rename(&self) -> bool {
        true
    }

    fn can_delete(&self) -> bool {
        true
    }

    fn can_copy(&self) -> bool {
        true
    }

    fn icon(&self) -> Option<SharedString> {
        None
    }
}

/// The texts of the dialogs that ask for the name of a new item.
#[derive(Clone)]
pub struct NamedItemsTexts {
    /// What to do while no item is selected.
    pub nothing: SharedString,
    pub add_title: SharedString,
    pub copy_title: SharedString,
    /// The label over the name's field.
    pub name: SharedString,
}

pub enum NamedItemsEvent {
    /// The items changed: added, removed, renamed, or their settings.
    Changed,
}

pub struct NamedItems<T: NamedItem> {
    applied: Vec<T>,
    /// The items as they are edited, each with a number that stays its own.
    items: Vec<(usize, T)>,
    next: usize,
    create: Rc<dyn Fn() -> T>,
    texts: NamedItemsTexts,
    master: Entity<MasterDetails<usize>>,
    _master_events: Subscription,
}

impl<T: NamedItem> EventEmitter<NamedItemsEvent> for NamedItems<T> {}

impl<T: NamedItem> Focusable for NamedItems<T> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.master.focus_handle(cx)
    }
}

impl<T: NamedItem> NamedItems<T> {
    /// `create` makes a new item, and `settings` what the page of the item with a number has under its name.
    pub fn new(
        items: Vec<T>,
        texts: NamedItemsTexts,
        create: impl Fn() -> T + 'static,
        settings: impl Fn(&Entity<Self>, usize, &mut Window, &mut App) -> AnyView + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let make_page = move |id: &usize, window: &mut Window, cx: &mut App| -> AnyView {
            let Some(this) = this.upgrade() else { return cx.new(|_| gpui::Empty).into() };
            let settings = settings(&this, *id, window, cx);
            Self::page(&this, *id, settings, cx)
        };
        let nothing = texts.nothing.clone();
        let master = cx.new(|cx| MasterDetails::new(nothing, make_page, window, cx));
        let events = cx.subscribe(&master, |this, _, event, cx| {
            if let MasterDetailsEvent::Removed(id) = event {
                this.items.retain(|(item, _)| item != id);
                cx.emit(NamedItemsEvent::Changed);
            }
        });
        let mut this = Self { applied: items, items: Vec::new(), next: 0, create: Rc::new(create), texts, master, _master_events: events };
        this.set_actions(cx);
        this.fill(cx);
        this
    }

    fn page(this: &Entity<Self>, id: usize, settings: AnyView, cx: &mut App) -> AnyView {
        let name = this.read(cx).item(id).filter(|item| item.can_rename()).map(T::name);
        let page = cx.new(|cx| NamedPage::new(name.as_deref(), settings, cx));
        let this = this.downgrade();
        cx.subscribe(&page, move |_, Renamed(name), cx| {
            this.update(cx, |this, cx| this.rename(id, name.clone(), cx)).ok();
        })
        .detach();
        page.into()
    }

    /// `createActions`.
    fn set_actions(&self, cx: &mut Context<Self>) {
        let text = |key: &str, otherwise: &'static str| {
            ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_else(|| otherwise.into())
        };
        let (add, delete, copy) = (
            text("action.NamedItemsListEditor.AddAction.text.add", "Add"),
            text("button.delete", "Delete"),
            text("action.NamedItemsListEditor.CopyAction.text.copy", "Copy"),
        );
        let this = cx.weak_entity();
        let all = |this: gpui::WeakEntity<Self>, holds: fn(&T) -> bool| {
            move |selected: &[usize], cx: &App| {
                let Some(this) = this.upgrade() else { return false };
                let this = this.read(cx);
                !selected.is_empty() && selected.iter().all(|id| this.item(*id).is_some_and(holds))
            }
        };
        let run = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| act(this, window, cx)).ok();
            }
        };
        let can_copy = {
            let this = this.clone();
            move |selected: &[usize], cx: &App| {
                let Some((this, id)) = this.upgrade().zip(selected.first()) else { return false };
                this.read(cx).item(*id).is_some_and(T::can_copy)
            }
        };
        let actions = vec![
            MasterAction::new("expui/general/add.svg", add, run(Self::add)).shortcut(ADD_KEY),
            MasterAction::new("expui/general/remove.svg", delete, run(Self::delete))
                .shortcut(DELETE_KEY)
                .enabled(all(this.clone(), T::can_delete)),
            MasterAction::new("expui/general/copy.svg", copy, run(Self::copy)).shortcut(COPY_KEY).enabled(can_copy),
        ];
        self.master.update(cx, |master, cx| master.set_actions(actions, cx));
    }

    fn node(id: usize, item: &T) -> MasterNode<usize> {
        MasterNode { icon: item.icon(), ..MasterNode::new(id, item.name()) }
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        self.items = self.applied.iter().cloned().zip(self.next..).map(|(item, id)| (id, item)).collect();
        self.next += self.items.len();
        let nodes = self.items.iter().map(|(id, item)| Self::node(*id, item)).collect();
        self.master.update(cx, |master, cx| master.set_nodes(nodes, cx));
    }

    pub fn master(&self) -> &Entity<MasterDetails<usize>> {
        &self.master
    }

    /// The items as they are edited (`getCurrentItems`).
    pub fn items(&self) -> impl Iterator<Item = &T> {
        self.items.iter().map(|(_, item)| item)
    }

    pub fn item(&self, id: usize) -> Option<&T> {
        self.items.iter().find(|(item, _)| *item == id).map(|(_, item)| item)
    }

    /// The number of the selected item.
    pub fn selected(&self, cx: &App) -> Option<usize> {
        self.master.read(cx).selected(cx)
    }

    /// Changes an item, for the settings on its page.
    pub fn update_item(&mut self, id: usize, change: impl FnOnce(&mut T), cx: &mut Context<Self>) {
        let Some((_, item)) = self.items.iter_mut().find(|(item, _)| *item == id) else { return };
        change(item);
        let node = Self::node(id, item);
        self.master.update(cx, |master, cx| {
            master.update_node(&id, |shown| (shown.name, shown.icon) = (node.name, node.icon), cx);
        });
        cx.emit(NamedItemsEvent::Changed);
        cx.notify();
    }

    fn rename(&mut self, id: usize, name: String, cx: &mut Context<Self>) {
        self.update_item(id, |item| item.set_name(name), cx);
    }

    /// Selects the item with a name (`selectItem`).
    pub fn select(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.items.iter().find(|(_, item)| item.name() == name) {
            self.select_soon(*id, false, window, cx);
        }
    }

    /// Selects an item once this list isn't in use, as its page needs it, and with `focuses` goes to the list.
    fn select_soon(&self, id: usize, focuses: bool, window: &mut Window, cx: &mut Context<Self>) {
        let master = self.master.clone();
        window.defer(cx, move |window, cx| {
            master.update(cx, |master, cx| master.select(Some(id), window, cx));
            if focuses {
                window.focus(&master.focus_handle(cx), cx);
            }
        });
    }

    pub fn is_modified(&self) -> bool {
        self.applied.len() != self.items.len() || self.items().zip(&self.applied).any(|(item, applied)| item != applied)
    }

    /// Takes the items as they are edited, and returns them.
    pub fn apply(&mut self) -> &[T] {
        self.applied = self.items().cloned().collect();
        &self.applied
    }

    /// Goes back to the items applied last, and selects the first.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill(cx);
        let master = self.master.clone();
        window.defer(cx, move |window, cx| master.update(cx, |master, cx| master.select_path(None, window, cx)));
        cx.notify();
    }

    /// Asks for a name that no item has, and adds what `make` makes under it (`askForProfileName`).
    fn ask(&mut self, title: SharedString, make: impl FnOnce(&Self) -> Option<T> + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let taken: Vec<String> = self.items().map(T::name).collect();
        let dialog = InputDialogOptions::new(title, self.texts.name.clone())
            .question()
            .accepts(move |name| !name.is_empty() && !taken.iter().any(|taken| taken == name));
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let add = move |name: String, cx: &mut App| {
            let add = move |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                let add = |this: &mut Self, cx: &mut Context<Self>| {
                    let Some(mut item) = make(this) else { return };
                    item.set_name(name);
                    this.add_item(item, window, cx);
                };
                this.update(cx, add).ok();
            };
            handle.update(cx, add).ok();
        };
        dialog.show(window, add, cx);
    }

    /// Adds an item, selects it and goes to the list (`addNewNode`, `selectNodeInTree`).
    pub fn add_item(&mut self, item: T, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next;
        self.next += 1;
        let node = Self::node(id, &item);
        self.items.push((id, item));
        self.master.update(cx, |master, cx| master.add_node(node, None, cx));
        self.select_soon(id, true, window, cx);
        cx.emit(NamedItemsEvent::Changed);
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let create = self.create.clone();
        self.ask(self.texts.add_title.clone(), move |_| Some(create()), window, cx);
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected(cx) else { return };
        self.ask(self.texts.copy_title.clone(), move |this| this.item(id).cloned(), window, cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let master = self.master.clone();
        // As in `select_soon`.
        window.defer(cx, move |window, cx| {
            master.update(cx, |master, cx| {
                let selected = master.selection(cx);
                master.remove(&selected, window, cx);
            });
        });
    }
}

impl<T: NamedItem> Render for NamedItems<T> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.master.clone()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};

    use super::*;

    #[derive(Clone, PartialEq, Debug)]
    struct Item(String);

    impl NamedItem for Item {
        fn name(&self) -> String {
            self.0.clone()
        }

        fn set_name(&mut self, name: String) {
            self.0 = name;
        }

        fn can_rename(&self) -> bool {
            self.0 != "Default"
        }

        fn can_delete(&self) -> bool {
            self.can_rename()
        }
    }

    fn list(cx: &mut TestAppContext) -> (Entity<NamedItems<Item>>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (items, cx) = cx.add_window_view(|window, cx| {
            let texts = NamedItemsTexts { nothing: "".into(), add_title: "Add".into(), copy_title: "Copy".into(), name: "Name:".into() };
            let items = ["Work", "Default", "Home 10", "Home 9"].map(|name| Item(name.into())).to_vec();
            let settings = |_: &Entity<NamedItems<Item>>, _, _: &mut Window, cx: &mut App| cx.new(|_| gpui::Empty).into();
            let mut items = NamedItems::new(items, texts, || Item(String::new()), settings, window, cx);
            items.reset(window, cx);
            items
        });
        cx.simulate_resize(size(px(620.), px(220.)));
        cx.run_until_parked_with_frame();
        (items, cx)
    }

    /// The places are the reference build's.
    #[gpui::test]
    fn the_divider_stops_at_the_least_widths(cx: &mut TestAppContext) {
        let (items, mut cx) = list(cx);
        let cx = &mut cx;
        items.update_in(cx, |items, window, cx| items.select("Work", window, cx));
        cx.run_until_parked_with_frame();
        let master = items.read_with(cx, |items, _| items.master.clone());
        let left_at = |share: f32, cx: &mut VisualTestContext| {
            master.update(cx, |master, cx| master.set_share(share, cx));
            cx.run_until_parked_with_frame();
            // The divider is where the page starts, less its own point.
            f32::from(cx.debug_bounds("details-component").expect("the page").left()) - 1.
        };
        assert_eq!([5., 200., 400., 600.].map(|to| left_at(to / 620., cx)), [100., 200., 399., 399.]);
        master.update(cx, |master, cx| {
            master.set_nodes(Vec::new(), cx);
            master.details().clone().update(cx, |details, cx| {
                details.set_content(None, cx);
                details.set_empty_text("Select an item to view or edit its details here", cx);
            });
        });
        // The longest word, "details", is 56 wide in the tests' font.
        assert_eq!([5., 540., 600.].map(|to| left_at(to / 620., cx)), [100., 539., 563.]);
    }

    /// As the reference build has them for these selections.
    #[gpui::test]
    fn the_menu_has_the_actions_as_they_are_enabled(cx: &mut TestAppContext) {
        let (items, mut cx) = list(cx);
        let mut menu = |rows: std::ops::Range<usize>| {
            let master = items.read_with(&cx, |items, _| items.master.clone());
            master.update(&mut cx, |master, cx| {
                let tree = master.tree().clone();
                tree.update(cx, |tree, cx| tree.select_many(tree.rows()[rows].iter().map(|row| row.id).collect(), cx));
                let entries = master.menu_entries(cx);
                let entry = |entry: &crate::popup_menu::MenuEntry| match entry {
                    crate::popup_menu::MenuEntry::Item(item) => (item.text.to_string(), item.shortcut.clone(), item.enabled),
                    _ => panic!("only actions"),
                };
                entries.iter().map(entry).collect::<Vec<_>>()
            })
        };
        let keys = if cfg!(target_os = "macos") { ["⌃N", "⌘⌫", "⌃D"] } else { ["Insert", "Alt+Delete", "Ctrl+D"] };
        let expected = |delete, copy| {
            let actions = [("Add", keys[0], true), ("Delete", keys[1], delete), ("Copy", keys[2], copy)];
            actions.map(|(text, key, enabled)| (text.to_owned(), Some(key.into()), enabled)).to_vec()
        };
        assert_eq!(menu(0..0), expected(false, false));
        // "Default", which can't be deleted here.
        assert_eq!(menu(0..1), expected(false, true));
        assert_eq!(menu(1..2), expected(true, true));
        assert_eq!(menu(1..3), expected(true, true));
        assert_eq!(menu(0..3), expected(false, true));
    }

    #[gpui::test]
    fn a_right_click_opens_the_menu(cx: &mut TestAppContext) {
        let (items, mut cx) = list(cx);
        let cx = &mut cx;
        let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
        assert_eq!(windows(cx), 1);
        // On "Home 9".
        cx.simulate_mouse_down(point(px(60.), px(65.)), gpui::MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(point(px(60.), px(65.)), gpui::MouseButton::Right, Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(windows(cx), 2);
        // "Add", then "Delete".
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked_with_frame();
        assert_eq!(windows(cx), 1);
        assert_eq!(names(&items, cx), ["Default", "Home 10", "Work"]);
    }

    fn names(items: &Entity<NamedItems<Item>>, cx: &mut VisualTestContext) -> Vec<String> {
        items.read_with(cx, |items, cx| items.master.read(cx).nodes().iter().map(|node| node.name.to_string()).collect())
    }

    /// The names of the selected item and of the one whose page shows.
    fn shown(items: &Entity<NamedItems<Item>>, cx: &mut VisualTestContext) -> [Option<String>; 2] {
        items.read_with(cx, |items, cx| {
            let master = items.master.read(cx);
            [master.selected(cx), master.shown().copied()].map(|id| id.and_then(|id| items.item(id)).map(Item::name))
        })
    }

    #[gpui::test]
    fn items_are_renamed_and_deleted(cx: &mut TestAppContext) {
        let (items, mut cx) = list(cx);
        let cx = &mut cx;
        assert_eq!(names(&items, cx), ["Default", "Home 9", "Home 10", "Work"]);
        assert_eq!(shown(&items, cx), [Some("Default".into()), Some("Default".into())]);
        // The first can't be deleted. The arrow's page comes a moment later.
        cx.update(|window, cx| window.focus(&items.focus_handle(cx), cx));
        cx.simulate_keystrokes(DELETE_KEY);
        cx.dispatch_action(crate::tree::SelectNext);
        assert_eq!(names(&items, cx).len(), 4);
        assert_eq!(shown(&items, cx), [Some("Home 9".into()), Some("Default".into())]);
        cx.advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked_with_frame();
        assert_eq!(shown(&items, cx)[1], Some("Home 9".into()));
        // It is renamed where it is, but not to nothing.
        cx.simulate_click(point(px(300.), px(27.)), Modifiers::default());
        cx.simulate_input("5 ");
        assert_eq!(names(&items, cx), ["Default", "Home 95", "Home 10", "Work"]);
        assert!(items.read_with(cx, |items, _| items.is_modified()));
        let page = |items: &Entity<NamedItems<Item>>, cx: &mut VisualTestContext| {
            let content = items.read_with(cx, |items, cx| items.master.read(cx).details().read(cx).content().cloned());
            content.expect("a page").downcast::<NamedPage>().unwrap_or_else(|_| panic!("a named page"))
        };
        let named = page(&items, cx);
        let field = named.read_with(cx, |page, _| page.name_field().cloned()).expect("a field");
        field.update(cx, |field, cx| field.set_text(" ", cx));
        cx.run_until_parked_with_frame();
        assert!(named.read_with(cx, |page, _| page.error().is_some()));
        assert_eq!(names(&items, cx)[1], "Home 95");
        // The next one is selected after it, and the last one's neighbor.
        cx.update(|window, cx| window.focus(&items.focus_handle(cx), cx));
        cx.simulate_keystrokes(DELETE_KEY);
        cx.run_until_parked_with_frame();
        assert_eq!(names(&items, cx), ["Default", "Home 10", "Work"]);
        assert_eq!(shown(&items, cx), [Some("Home 10".into()), Some("Home 10".into())]);
        items.update_in(cx, |items, window, cx| items.select("Work", window, cx));
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes(DELETE_KEY);
        cx.run_until_parked_with_frame();
        assert_eq!(shown(&items, cx), [Some("Home 10".into()), Some("Home 10".into())]);
        items.update_in(cx, |items, window, cx| items.reset(window, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(names(&items, cx), ["Default", "Home 9", "Home 10", "Work"]);
        assert!(!items.read_with(cx, |items, _| items.is_modified()));
    }

    #[gpui::test]
    fn a_copy_asks_for_a_name_of_its_own(cx: &mut TestAppContext) {
        let (items, mut cx) = list(cx);
        let cx = &mut cx;
        cx.update(|window, cx| window.focus(&items.focus_handle(cx), cx));
        cx.simulate_keystrokes(COPY_KEY);
        cx.run_until_parked();
        let windows = cx.windows();
        let mut dialog = VisualTestContext::from_window(*windows.last().expect("the dialog"), cx);
        // The name of another isn't accepted.
        for (typed, windows) in [("Work", 2), ("2", 1)] {
            dialog.simulate_input(typed);
            dialog.simulate_keystrokes("enter");
            dialog.run_until_parked();
            assert_eq!(dialog.windows().len(), windows, "after {typed}");
        }
        cx.run_until_parked_with_frame();
        assert_eq!(names(&items, cx), ["Default", "Home 9", "Home 10", "Work", "Work2"]);
        assert_eq!(shown(&items, cx), [Some("Work2".into()), Some("Work2".into())]);
    }
}
