//! Pages with the details of something.

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div,
};
use jolt_ui::details_component::{BannerAction, DetailsComponent};
use jolt_ui::grid_layout_manager::Rectangle;
use jolt_ui::gui_form;
use jolt_ui::master_details::{Choice, DELETE_KEY, MasterAction, MasterDetails, MasterNode};
use jolt_ui::named_items::{NamedItem, NamedItems, NamedItemsTexts};
use jolt_ui::named_page::NamedPage;

use super::sized;
use crate::gallery::Content;
use crate::specimen::{focusable, opened, section, still};

/// What empties a field.
const CLEARS: &[&str] = &[if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, "backspace"];
const TEXT_ICON: &str = "expui/fileTypes/text.svg";

/// A label this far from the left and top, or in the middle of the height.
struct Label(f32, Option<i32>);

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (left, top) = (self.0 as i32, self.1);
        jolt_ui::size_aware(move |size, window, cx| {
            let text = "The page";
            let label = gui_form::label_size(text, window, cx);
            let (y, height) = top.map_or((0, f32::from(size.height) as i32), |top| (top, label.height));
            let bounds = Rectangle { x: left, y, width: label.width, height };
            div().relative().size_full().children(gui_form::label(text, Some(bounds), cx))
        })
    }
}

#[derive(Clone, PartialEq)]
struct Place {
    name: String,
    has_icon: bool,
}

impl NamedItem for Place {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn set_name(&mut self, name: String) {
        self.name = name;
    }

    fn can_rename(&self) -> bool {
        self.name != "Default"
    }

    fn icon(&self) -> Option<SharedString> {
        self.has_icon.then(|| TEXT_ICON.into())
    }
}

fn places(names: &[&str], has_icon: bool, selected: &str, window: &mut Window, cx: &mut App) -> Entity<NamedItems<Place>> {
    let items = names.iter().map(|name| Place { name: name.to_string(), has_icon }).collect();
    let texts = NamedItemsTexts {
        nothing: "Select an item to view or edit its details here".into(),
        add_title: "New Item".into(),
        copy_title: "Copy Item".into(),
        name: "Name:".into(),
    };
    cx.new(|cx| {
        let create = move || Place { name: String::new(), has_icon };
        let settings = |_: &Entity<NamedItems<Place>>, _, _: &mut Window, cx: &mut App| cx.new(|_| Label(10., Some(4))).into();
        let mut items = NamedItems::new(items, texts, create, settings, window, cx);
        // Several selected ones have a page of their own.
        items.master().clone().update(cx, |list, _| {
            list.set_page_of_several(|ids, _, cx| {
                let page = cx.new(|cx| {
                    let mut page = DetailsComponent::new(false);
                    page.set_empty_text(format!("{} items are selected", ids.len()), cx);
                    page
                });
                Some(page.into())
            });
        });
        items.select(selected, window, cx);
        items
    })
}

/// Items in groups, with an action that offers a list.
fn groups(selected: &[u8], window: &mut Window, cx: &mut App) -> Entity<MasterDetails<u8>> {
    let item = |id, name: &'static str| MasterNode::new(id, name).icon(TEXT_ICON);
    let nodes = vec![
        MasterNode::new(0, "Application").bold().children(vec![item(1, "Client"), item(2, "Server")]),
        MasterNode::new(3, "JAR").bold().children(vec![item(4, "Library")]),
    ];
    let choice = |name: &'static str, icon: Option<&'static str>| Choice { id: name.into(), text: name.into(), icon: icon.map(Into::into) };
    let choices = vec![choice("Application", Some(TEXT_ICON)), choice("JAR", Some(TEXT_ICON)), choice("Other", None)];
    let actions = vec![
        MasterAction::group("expui/general/add.svg", "Add", choices, |_, _, _| {}).preselected(1),
        MasterAction::new("expui/general/remove.svg", "Delete", |_, _| {}).shortcut(DELETE_KEY).enabled(|selected, _| !selected.is_empty()),
    ];
    cx.new(|cx| {
        let page = |_: &u8, _: &mut Window, cx: &mut App| cx.new(|_| Label(10., Some(4))).into();
        let mut list = MasterDetails::new("Nothing is selected", page, window, cx);
        list.set_nodes(nodes, cx);
        list.set_actions(actions, cx);
        for selected in selected {
            list.select(Some(*selected), window, cx);
        }
        list
    })
}

/// The focus of the field with the selected item's name.
fn name_focus(items: &Entity<NamedItems<Place>>, cx: &App) -> FocusHandle {
    let details = items.read(cx).master().read(cx).details().read(cx);
    let page = details.content().and_then(|page| page.clone().downcast::<NamedPage>().ok());
    let field = page.and_then(|page| page.read(cx).name_field().cloned());
    field.map_or_else(|| items.focus_handle(cx), |field| field.focus_handle(cx))
}

pub fn details(window: &mut Window, cx: &mut App) -> Content {
    let label: AnyView = cx.new(|_| Label(0., None)).into();
    let mut page = |content: Option<AnyView>, prefix: &[&'static str], actions: Vec<BannerAction>| {
        cx.new(|cx| {
            let mut page = DetailsComponent::new(true);
            page.set_empty_text("Nothing to show", cx);
            page.set_prefix(prefix.iter().map(|text| (*text).into()).collect(), cx);
            page.set_text(vec!["Compiler".into(), "Annotation Processors".into()], cx);
            page.set_actions(actions, cx);
            page.set_content(content, cx);
            page
        })
    };
    let actions = vec![
        BannerAction::new("Reset", |_, _| {}),
        BannerAction::new("Hidden", |_, _| {}).enabled(false),
        BannerAction::new("Copy to IDE", |_, _| {}),
    ];
    let path = page(Some(label.clone()), &["Project"], Vec::new());
    let links = page(Some(label), &["Project"], actions);
    let nothing = page(None, &[], Vec::new());
    let names = ["Work", "Default", "Home 10", "Home 9"];
    let mut list = |names: &[&str], has_icon, selected: &str| places(names, has_icon, selected, window, cx);
    let default = list(&names, false, "Default");
    let named = list(&names, false, "Home 9");
    let [name, no_name] = [(); 2].map(|()| list(&names, false, "Home 9"));
    let (none, icons) = (list(&[], true, ""), list(&["Work", "Default", "Home"], true, "Default"));
    let several = list(&names, false, "Work");
    let tree = several.read(cx).master().read(cx).tree().clone();
    // Once the list has selected its own.
    window.defer(cx, move |_, cx| {
        tree.update(cx, |tree, cx| tree.select_many(tree.rows()[1..].iter().map(|row| row.id).collect(), cx));
    });
    let [with_page, group] = [&[1][..], &[1, 3]].map(|selected| groups(selected, window, cx));
    Content::new(move |_, cx| {
        let page = |page: &Entity<DetailsComponent>| sized(460., 120., page);
        let list = |list: &Entity<NamedItems<Place>>| sized(620., 220., list);
        let with_menu = named.read(cx).master().clone();
        let [offering, with_menu_too] = [(); 2].map(|()| with_page.clone());
        vec![
            section("A page", vec![still("A path", page(&path)), still("Links", page(&links)), still("Nothing", page(&nothing))])
                .note("Where the page is, in bold over it, and links at the right of that."),
            section(
                "A list with a page for each",
                vec![
                    still("One that can't be renamed", list(&default)),
                    focusable("One with a name", list(&named)).focused_by(named.focus_handle(cx)).mouse_at(60., 180.),
                    focusable("Its name", list(&name)).focused_by(name_focus(&name, cx)).mouse_at(60., 180.),
                    focusable("No name", list(&no_name)).focused_by(name_focus(&no_name, cx)).mouse_at(60., 180.).typed_keys(CLEARS),
                    still("None", list(&none)),
                    still("Icons", list(&icons)),
                    focusable("Several", list(&several)).focused_by(several.focus_handle(cx)).mouse_at(60., 180.),
                ],
            )
            .note("The buttons add, delete and copy an item. The first asks for its name, which no other has."),
            section(
                "A list with groups",
                vec![
                    still("A page", sized(620., 220., &with_page)),
                    focusable("A group", sized(620., 220., &group)).focused_by(group.focus_handle(cx)).mouse_at(60., 180.),
                    opened("A menu without groups", move |bounds, window, cx| {
                        with_menu.update(cx, |list, cx| list.show_menu(bounds.bottom_left(), window, cx));
                    }),
                    opened("What can be added", move |bounds, window, cx| {
                        offering.update(cx, |list, cx| list.offer_at(0, bounds.bottom_left(), window, cx));
                    }),
                    opened("Its menu", move |bounds, window, cx| {
                        with_menu_too.update(cx, |list, cx| list.show_menu(bounds.bottom_left(), window, cx));
                    }),
                ],
            )
            .note("The first button offers a list, which is a submenu in the tree's menu."),
        ]
    })
}
