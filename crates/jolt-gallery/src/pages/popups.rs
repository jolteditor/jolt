//! What opens in a window of its own.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, div, px,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::button::Button;
use jolt_ui::documentation_pane::{self, Documentation, MarkdownText};
use jolt_ui::help_tooltip::{HelpTooltip, TipPanel};
use jolt_ui::highlight_hover_popup::{self, Contents, Fix, Place, ShownPopup};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, Numbering, PopupWindow};
use jolt_ui::lookup_popup::{Anchor, Lookup, LookupContents, LookupItem};
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::validation_popup::ValidationTooltip;

use crate::gallery::{Content, say};
use crate::specimen::{Specimen, opened, rested, section, still};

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
        let popup = PopupWindow::open(
            title.map(SharedString::from),
            entries(),
            style,
            bounds.bottom_left(),
            window,
            |chosen, cx| say(format!("Chose {chosen}"), cx),
            cx,
        );
        // It stays until a choice, Escape or a click elsewhere closes it.
        std::mem::forget(popup);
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

pub fn completion(_: &mut Window, _: &mut App) -> Content {
    fn contents() -> LookupContents {
        let item = |text: &'static str, tail: &'static str, kind: &'static str, icon: &str| LookupItem {
            text: text.into(),
            matched: vec![0..2],
            tail: tail.into(),
            type_text: kind.into(),
            icon: Some(format!("expui/nodes/{icon}.svg").into()),
            ..Default::default()
        };
        let items = vec![
            LookupItem { bold: true, ..item("render", "(&mut self, window, cx)", "impl IntoElement", "method") },
            item("rev", "()", "Rev<Self>", "method"),
            item("reduce", "(f)", "Option<Self::Item>", "method"),
            LookupItem { strikeout: true, ..item("rename_ids", "(renamed)", "()", "method") },
            item("reference", "", "Vec<Function>", "field"),
        ];
        LookupContents { items: Rc::new(items), focused: true, documents: true, ..Default::default() }
    }
    let shown: Rc<RefCell<Option<Lookup>>> = Rc::default();
    Content::new(move |_, _| {
        let shown = shown.clone();
        let open = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            if let Some(lookup) = shown.borrow_mut().take() {
                return lookup.close(cx);
            }
            let theme = cx.theme();
            let (font, size) = (theme.editor_font(), theme.editor_font_size);
            let anchor = Anchor { at: bounds.bottom_left(), line_height: px(22.) };
            *shown.borrow_mut() =
                Some(Lookup::open(contents(), anchor, font, size, Rc::new(|_, cx| say("Chose a completion", cx)), window, cx));
        };
        vec![
            section("Suggestions", vec![opened("List", open)])
                .note("The editor keeps the focus and the keys. Press the button again to close it."),
        ]
    })
}

fn documented() -> Documentation {
    Documentation {
        path: Some("jolt_ui::button".into()),
        definition: Some("pub fn default_button(mut self, default: bool) -> Self".into()),
        language: Some("rust".into()),
        description:
            "Makes it the **default** button, which is filled.\n\n- `Enter` presses it in a dialog.\n- There is one in a dialog.\n\n\
                      See [the guidelines](https://jolteditor.com)."
                .into(),
        markdown: true,
    }
}

pub fn documentation(_: &mut Window, _: &mut App) -> Content {
    let shown: Rc<RefCell<Option<(&'static str, ShownPopup)>>> = Rc::default();
    Content::new(move |_, cx| {
        let popup = |name: &'static str, message: Option<&'static str>, documented_too: bool| {
            let shown = shown.clone();
            opened(name, move |bounds, window, cx| {
                if let Some((of, popup)) = shown.borrow_mut().take() {
                    popup.close(cx);
                    if of == name {
                        return;
                    }
                }
                let (documentation, fix) = (documented(), Fix::Found("Remove unused import".into()));
                let contents = Contents {
                    message,
                    fix: message.is_some().then_some(&fix),
                    shows_fix: true,
                    documentation: documented_too.then_some((&documentation, |_, _, _| Vec::new())),
                    documents_on_hover: true,
                };
                let place = Place::Under { at: bounds.bottom_left(), line_height: px(22.) };
                *shown.borrow_mut() =
                    Some((name, highlight_hover_popup::show(&contents, place, Rc::new(|_, cx| say("Pressed a fix", cx)), window, cx)));
            })
        };
        let markdown = "### A heading\nText with `code`, **bold** and *italic*, and a [link](https://jolteditor.com).\n\n1. One\n2. Two\n\n\
                        > A quote\n\n```\nlet code = true;\n```";
        let background = documentation_pane::background(cx);
        vec![
            section(
                "Over the editor",
                vec![
                    popup("Problem", Some("unused import: <code>gpui::div</code>"), false),
                    popup("Documentation", None, true),
                    popup("Problem and documentation", Some("unused import: <code>gpui::div</code>"), true),
                ],
            )
            .note("Press a button again to close its popup."),
            section(
                "In a pane",
                vec![still("Markdown", div().p(px(8.)).bg(background).child(MarkdownText::new(markdown, 360., background)))],
            ),
        ]
    })
}

pub fn tooltips(_: &mut Window, cx: &mut App) -> Content {
    let panel = cx.new(|_| TipPanel("Refresh".into()));
    let validation = [ValidationTooltip::default(), ValidationTooltip::default()].map(Rc::new);
    Content::new(move |window, cx| {
        let button = |id: &'static str, help: HelpTooltip| help.wrap(div_with_id(id).child(Button::new((id, 0usize), "Rest here")), id);
        let tip = panel.read(cx).size(window, cx);
        let text = "Shows the changes since the last commit, with those that are staged.";
        let field = |index: usize, message: &'static str, warning: bool| {
            let tooltip = validation[index].clone();
            opened(message, move |bounds, window, cx| {
                tooltip.show(None, bounds.origin, 0., window, cx);
                tooltip.show(Some((message.to_owned(), warning)), bounds.origin, 0., window, cx);
            })
        };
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
            section("Contents", vec![still("Title alone", div().w(tip.width).h(tip.height).child(panel.clone()))]),
            section("Validation", vec![field(0, "Branch name contains ..", false), field(1, "Another branch differs only in case", true)]),
        ]
    })
}

fn div_with_id(id: &'static str) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div().id(id)
}
