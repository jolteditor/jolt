//! What opens in a window of its own.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
};
use jolt_ui::button::Button;
use jolt_ui::form::{BorderedField, FIELD_INSETS, Outline, context_help_for};
use jolt_ui::help_tooltip::{HelpTooltip, TipPanel};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, Numbering};
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::text_field::TextField;
use jolt_ui::validation_popup::ValidationTooltip;

use super::{open_list, say_choice, text_field};
use crate::gallery::Content;
use crate::specimen::{Specimen, opened, opens, rested, section, still};

/// Has the menu that the page shows, and draws it over the window.
#[derive(Default)]
struct MenuHost {
    menu: ContextMenu,
}

impl Render for MenuHost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.menu.render(window))
    }
}

fn menu_item(text: &'static str, shortcut: &'static str, icon: MenuIcon) -> MenuItem {
    MenuItem { shortcut: (!shortcut.is_empty()).then(|| shortcut.into()), icon, ..MenuItem::new(text, text) }
}

pub fn menus(_: &mut Window, cx: &mut App) -> Content {
    fn entries(toggles: bool) -> Vec<MenuEntry> {
        let path = |path: &'static str| MenuIcon::Path(path.into());
        let item = MenuEntry::Item;
        let new = ["File", "Directory", "Scratch File"].map(|text| item(menu_item(text, "", MenuIcon::None)));
        if toggles {
            return vec![
                item(menu_item("Show Line Numbers", "", MenuIcon::Checked)),
                item(menu_item("Show Whitespace", "", MenuIcon::Unchecked)),
                MenuEntry::Separator,
                item(menu_item("Font Size", "", MenuIcon::None)),
            ];
        }
        vec![
            item(MenuItem { submenu: Some(new.into()), ..menu_item("New", "", MenuIcon::None) }),
            MenuEntry::Separator,
            item(menu_item("Cut", "⌘X", path("expui/general/cut.svg"))),
            item(menu_item("Copy", "⌘C", path("expui/general/copy.svg"))),
            item(MenuItem { enabled: false, ..menu_item("Paste", "⌘V", path("expui/general/paste.svg")) }),
            MenuEntry::Separator,
            item(menu_item("Rename…", "⇧F6", MenuIcon::None)),
            item(MenuItem { unported: true, ..menu_item("Move…", "F6", MenuIcon::None) }),
        ]
    }
    let host = cx.new(|_| MenuHost::default());
    let shown = host.clone();
    Content::new(move |_, _| {
        let menu = |name: &'static str, toggles: bool| {
            let host = shown.clone();
            opened(name, move |bounds, window, cx| {
                host.update(cx, |host, cx| {
                    let at = bounds.bottom_left();
                    ContextMenu::show(host, |host| &mut host.menu, entries(toggles), at, |_, _, _, _| {}, window, cx);
                });
            })
        };
        vec![section("Menus", vec![menu("Icons, shortcuts and a submenu", false), menu("Toggles", true)])]
    })
    .over(host)
}

/// A specimen that opens a list popup.
fn list(name: &'static str, title: Option<&'static str>, style: ListStyle, entries: impl Fn() -> Vec<ListEntry> + 'static) -> Specimen {
    opened(name, move |bounds, window, cx| {
        open_list(title.map(SharedString::from), entries(), bounds.bottom_left(), style, window, say_choice, cx);
    })
}

pub fn list_popups(_: &mut Window, _: &mut App) -> Content {
    fn item(text: &'static str) -> ListItem {
        ListItem::new(text, text)
    }
    fn actions() -> Vec<ListEntry> {
        let shortcut = |item: ListItem, shortcut: &'static str| ListItem { shortcut: Some(shortcut.into()), ..item };
        vec![
            ListEntry::Item(shortcut(item("Update Project…").icon("expui/vcs/update.svg"), "⌘T")),
            ListEntry::Item(shortcut(item("Commit…").icon("expui/vcs/commit.svg"), "⌘K")),
            ListEntry::Item(shortcut(item("Push…").icon("expui/vcs/push.svg"), "⇧⌘K")),
            ListEntry::Separator,
            ListEntry::Item(item("New Branch…").icon("expui/general/add.svg")),
            ListEntry::Item(item("Checkout Tag…").enabled(false)),
            ListEntry::Header("Recent".into()),
            ListEntry::Item(item("master").submenu(true)),
            ListEntry::Item(item("gallery").submenu(true).note("origin/gallery")),
        ]
    }
    fn plain() -> Vec<ListEntry> {
        ["Rust", "TypeScript", "Python"].map(|text| ListEntry::Item(item(text))).into()
    }
    fn toggles() -> Vec<ListEntry> {
        vec![ListEntry::Item(item("Show Tags").toggle(true)), ListEntry::Item(item("Group by Directory").toggle(false))]
    }
    Content::new(move |_, _| {
        let style = ListStyle::default();
        vec![section(
            "List popups",
            vec![
                list("Actions", None, style, actions),
                list("With a title", Some("Choose Language"), style, plain),
                list("Numbered", Some("Switch To"), ListStyle { numbering: Numbering::Digits, ..style }, plain),
                list("Toggles", None, style, toggles),
                list("Empty", None, style, Vec::new),
            ],
        )]
    })
}

/// A field whose text is checked, with what is wrong with it over it.
struct Checked {
    field: Entity<TextField>,
    warning: bool,
    check: Box<dyn Fn(&str) -> Option<&'static str>>,
    tooltip: ValidationTooltip,
}

impl Checked {
    fn new(text: &str, warning: bool, check: impl Fn(&str) -> Option<&'static str> + 'static, cx: &mut Context<Self>) -> Self {
        let field = text_field(text, cx);
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        cx.on_release(|this, cx| this.tooltip.close(cx)).detach();
        Self { field, warning, check: Box::new(check), tooltip: ValidationTooltip::default() }
    }
}

impl Render for Checked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field.read(cx);
        let wrong = (self.check)(field.text()).map(|message| (message.to_owned(), self.warning));
        let outline = wrong.is_some().then_some(if self.warning { Outline::Warning } else { Outline::Error });
        let tooltip = self.tooltip.over(wrong, self.field.focus_handle(cx), field.text(), FIELD_INSETS);
        div().relative().flex_none().child(tooltip).child(BorderedField::new(self.field.clone(), 200.).outline(outline))
    }
}

pub fn tooltips(_: &mut Window, cx: &mut App) -> Content {
    let panel = cx.new(|_| TipPanel("Refresh".into()));
    let branch = cx.new(|cx| Checked::new("feature..login", false, |text| text.contains("..").then_some("Branch name contains .."), cx));
    let case = cx.new(|cx| {
        let differs = |text: &str| text != "main" && text.eq_ignore_ascii_case("main");
        Checked::new("Main", true, move |text| differs(text).then_some("Another branch differs only in case"), cx)
    });
    Content::new(move |window, cx| {
        let button = |id: &'static str, help: HelpTooltip| help.wrap(div_with_id(id).child(Button::new((id, 0usize), "Rest here")), id);
        let tip = panel.read(cx).size(window, cx);
        let text = "Shows the changes since the last commit, with those that are staged.";
        vec![
            section(
                "Help tooltips",
                vec![
                    rested("Title", button("title", HelpTooltip::new("Refresh"))),
                    rested("Shortcut", button("shortcut", HelpTooltip::new("Refresh").shortcut(Some("⌘R".into())))),
                    rested("Description", button("description", HelpTooltip::new("Refresh").description(text))),
                    rested("Link", button("link", HelpTooltip::new("Refresh").description(text).link("Learn more", None))),
                ],
            )
            .note("They show once the mouse rests."),
            section("Context help", vec![rested("Icon", context_help_for("context-help", text, window, cx))])
                .note("It goes beside a setting that needs explaining."),
            section("Contents", vec![still("Title alone", div().w(tip.width).h(tip.height).child(panel.clone()))]),
            section("Validation", vec![opens("An error", branch.clone()), opens("A warning", case.clone())]).note(
                "While the field has the focus or the mouse is over it, and its text is wrong. Escape or a press elsewhere hides it.",
            ),
        ]
    })
}

fn div_with_id(id: &'static str) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div().id(id)
}
