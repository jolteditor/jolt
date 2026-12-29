//! What opens in a window of its own.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, point, px, size,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::action_info_popup::{ActionInfo, ActionInfoOptions, ActionInfoPopups, PopupSize};
use jolt_ui::badge::Badge;
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::current_theme::main_toolbar;
use jolt_ui::field_extensions::Extension;
use jolt_ui::floating_menu_bar::{ClockTime, FloatingMenuBar, FloatingMenuBarEvent};
use jolt_ui::form::{BorderedField, FIELD_INSETS, Outline, context_help_for};
use jolt_ui::help_tooltip::{HelpTooltip, TipPanel, tipped};
use jolt_ui::list_popup::{EMPTY_ICON, ListEntry, ListItem, ListStyle, Numbering, PopupChain};
use jolt_ui::menu_bar::{BarMenu, Header, MenuBar, MenuBarEvent};
use jolt_ui::mnemonic::Mnemonic;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::text_field::TextField;
use jolt_ui::validation_popup::ValidationTooltip;

use super::{open_list, say_choice, text_field};
use crate::gallery::{Content, say};
use crate::specimen::{Specimen, hovered, opened, opens, rested, section, still};

/// Has the menus that the page shows, and draws them over the window.
struct MenuHost {
    menu: ContextMenu,
    bar: Entity<MenuBar>,
}

impl MenuHost {
    fn new(cx: &mut Context<Self>) -> Self {
        let bar = cx.new(|_| MenuBar::new(Rc::new(|_| bar_menus())));
        cx.subscribe(&bar, |_, _, MenuBarEvent::Chosen(id), cx| say(id.clone(), cx)).detach();
        Self { menu: Default::default(), bar }
    }
}

impl Render for MenuHost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.menu.render(window)).child(self.bar.clone())
    }
}

fn bar_menus() -> Vec<BarMenu> {
    let menu = |text: &'static str, letter: usize, entries: &[(&'static str, &'static str, usize)]| BarMenu {
        id: text.into(),
        text: text.into(),
        mnemonic: Some(Mnemonic::new(text, letter)),
        entries: entries
            .iter()
            .map(|&(text, shortcut, letter)| {
                let mnemonic = Some(Mnemonic::new(text, letter));
                MenuEntry::Item(MenuItem { mnemonic, ..menu_item(text, shortcut, MenuIcon::None) })
            })
            .collect(),
    };
    vec![
        menu("File", 0, &[("Open…", "Ctrl+O", 0), ("Save All", "Ctrl+S", 0), ("Exit", "", 1)]),
        menu("Edit", 0, &[("Undo", "Ctrl+Z", 0), ("Redo", "Ctrl+Shift+Z", 0)]),
        menu("Help", 0, &[("About", "", 0)]),
    ]
}

fn menu_item(text: &'static str, shortcut: &'static str, icon: MenuIcon) -> MenuItem {
    MenuItem { shortcut: (!shortcut.is_empty()).then(|| shortcut.into()), icon, ..MenuItem::new(text, text) }
}

/// Actions with badges: a text, its icon, its badge, whether that is at the end, its shortcut and its second text.
type Badged = (&'static str, Option<&'static str>, Option<Badge>, bool, Option<&'static str>, Option<&'static str>);

fn badged_actions(cx: &App) -> [Badged; 9] {
    [
        ("Simple Action", None, None, false, None, None),
        ("Action with Icon", Some("expui/general/settings.svg"), None, false, Some("⌘T"), None),
        ("Action with Badge", None, Some(Badge::beta(cx)), false, None, None),
        ("At the End", None, Some(Badge::new_badge(cx)), true, None, None),
        ("With a Shortcut", None, Some(Badge::alpha(cx)), false, Some("⌘K"), None),
        ("Disabled", None, Some(Badge::beta(cx)), false, None, None),
        ("The Longest of the Actions", Some("expui/general/filter.svg"), Some(Badge::trial(cx)), false, Some("⇧⌘K"), None),
        ("With a Second Text", None, Some(Badge::free(cx)), false, None, Some("second")),
        ("Both at the End", None, Some(Badge::free(cx)), true, None, Some("second")),
    ]
}

/// The menu bars of windows in full screen that the page shows: one that the mouse unfolds, and some that stay as they are.
struct FullScreenBars {
    live: Entity<FloatingMenuBar>,
    held: Vec<(&'static str, Entity<FloatingMenuBar>)>,
}

impl FullScreenBars {
    fn new(cx: &mut App) -> Self {
        let bar = |cx: &mut App| {
            let bar = cx.new(|cx| FloatingMenuBar::new(Rc::new(|_| bar_menus()), cx));
            let told = |_, event: &FloatingMenuBarEvent, cx: &mut App| match event {
                FloatingMenuBarEvent::Chosen(id) => say(id.clone(), cx),
                FloatingMenuBarEvent::ExitFullScreen => say("Leaves full screen", cx),
            };
            cx.subscribe(&bar, told).detach();
            bar
        };
        let live = bar(cx);
        let time = |hours, minutes, to_24| ClockTime { hours, minutes, to_24 };
        let afternoon = time(13, 47, true);
        let states = [
            ("Unfolded", 1., afternoon),
            ("Names", 1., afternoon),
            ("Leaving full screen", 1., afternoon),
            ("Morning", 1., time(9, 5, false)),
            ("Afternoon", 1., time(16, 59, false)),
            ("Evening", 1., time(20, 36, true)),
            ("Night", 1., time(0, 28, false)),
            ("25 percent", 0.25, afternoon),
            ("50 percent", 0.5, afternoon),
            ("75 percent", 0.75, afternoon),
            ("90 percent", 0.9, afternoon),
        ];
        let held = states.map(|(name, progress, time)| {
            let bar = bar(cx);
            bar.update(cx, |bar, cx| {
                bar.hold_at(progress, cx);
                bar.stop_clock(time, cx);
            });
            (name, bar)
        });
        Self { live, held: held.into() }
    }

    fn specimens(&self, cx: &App) -> Vec<Specimen> {
        const WIDTH: f32 = 560.;
        let color = cx.theme().color_or("Component.borderColor", 0x43454A);
        let window = div().relative().w(px(WIDTH)).h(px(90.)).border_1().border_color(color);
        let live = window.child(div().absolute().top_0().left_0().w_full().child(self.live.clone()));
        let held = self.held.iter().map(|(name, bar)| {
            let bar = div().w(px(WIDTH)).child(bar.clone());
            match *name {
                "Names" => hovered(*name, bar).mouse_at(50., 10.),
                "Leaving full screen" => hovered(*name, bar).mouse_at(WIDTH - 10., 10.),
                name => still(name, bar),
            }
        });
        std::iter::once(still("In a window", live)).chain(held).collect()
    }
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
    let host = cx.new(MenuHost::new);
    let in_full_screen = FullScreenBars::new(cx);
    let shown = host.clone();
    Content::new(move |_, cx| {
        let menu = |name: &'static str, toggles: bool| {
            let host = shown.clone();
            opened(name, move |bounds, window, cx| {
                host.update(cx, |host, cx| {
                    let at = bounds.bottom_left();
                    ContextMenu::show(host, |host| &mut host.menu, entries(toggles), at, |_, _, _, _| {}, window, cx);
                });
            })
        };
        let host = shown.clone();
        // A menu has them after the texts only, and no second texts.
        let badges = opened("With badges", move |bounds, window, cx| {
            let entries = badged_actions(cx).map(|(text, icon, badge, _, shortcut, _)| {
                let icon = icon.map_or(MenuIcon::None, |path| MenuIcon::Path(path.into()));
                let item = MenuItem { second_icon: badge.map(Into::into), ..menu_item(text, shortcut.unwrap_or_default(), icon) };
                MenuEntry::Item(MenuItem { enabled: text != "Disabled", ..item })
            });
            host.update(cx, |host, cx| {
                ContextMenu::show(host, |host| &mut host.menu, entries.into(), bounds.bottom_left(), |_, _, _, _| {}, window, cx);
            });
        });
        let host = shown.clone();
        // As in the main menu on Windows and Linux; context menus have check marks for all of them.
        let toggles = opened("Toggles with icons", move |bounds, window, cx| {
            let own = |text, path: &'static str, on| menu_item(text, "", MenuIcon::Toggle { path: path.into(), on });
            let entries = [
                own("On, with an Icon", "expui/general/filter.svg", true),
                own("Off, with an Icon", "expui/general/settings.svg", false),
                MenuItem { enabled: false, ..own("On and Disabled", "expui/general/filter.svg", true) },
                menu_item("On", "", MenuIcon::Checked),
                menu_item("Off", "", MenuIcon::Unchecked),
                menu_item("Cut", "", MenuIcon::Path("expui/general/cut.svg".into())),
            ];
            host.update(cx, |host, cx| {
                let entries = entries.map(MenuEntry::Item).into();
                ContextMenu::show(host, |host| &mut host.menu, entries, bounds.bottom_left(), |_, _, _, _| {}, window, cx);
            });
        });
        let toggles = toggles.then_mouse_at(60., 20.);
        let host = shown.clone();
        let tall = opened("Taller than the screen", move |bounds, window, cx| {
            host.update(cx, |host, cx| {
                let item = |number: usize| MenuEntry::Item(MenuItem::new(format!("tall-{number}"), format!("Item {number}")));
                let items = (1..=80).map(item).collect();
                ContextMenu::show(host, |host| &mut host.menu, items, bounds.bottom_left(), |_, _, _, _| {}, window, cx);
            });
        });
        let host = shown.clone();
        // Over its button, as in a window's header.
        let bar = opened("Over a window's header", move |bounds, window, cx| {
            let height = main_toolbar::COMPACT_HEADER_HEIGHT;
            let place = Bounds::new(point(bounds.left(), bounds.bottom() - height), size(px(400.), height));
            let background = main_toolbar::background(cx.theme(), true);
            let bar = host.read(cx).bar.clone();
            bar.update(cx, |bar, cx| {
                bar.set_header(Some(Header {
                    bounds: place,
                    background,
                    gradient: None,
                    colored: false,
                    merged: false,
                    full_screen: false,
                    names: None,
                }));
                bar.toggle(window, cx);
            });
        });
        vec![
            section("Menus", vec![menu("Icons, shortcuts and a submenu", false), menu("Toggles", true), toggles, badges, tall]),
            section("Menu bar", vec![bar]).note("Shown by the menu button on Windows and Linux."),
            section("Menu bar in full screen", in_full_screen.specimens(cx))
                .note("At the top edge of a window on Windows and Linux. In the first box it unfolds when the mouse gets to that edge."),
        ]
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
    fn badges(cx: &App) -> Vec<ListEntry> {
        let entry = |(text, icon, badge, at_end, shortcut, second): Badged| {
            let item = item(text).icon(icon.unwrap_or(EMPTY_ICON)).enabled(text != "Disabled");
            ListEntry::Item(ListItem {
                second_icon: badge.map(Into::into),
                second_icon_at_end: at_end,
                shortcut: shortcut.map(Into::into),
                secondary: second.map(Into::into),
                ..item
            })
        };
        badged_actions(cx).into_iter().map(entry).collect()
    }
    /// Rows that open a next step; the second one can also be chosen.
    fn steps(group: Option<&str>, cx: &App) -> Vec<ListEntry> {
        let items = match group {
            None => vec![item("One"), item("Both").with_step(cx), item("Only").submenu(true), item("Off").submenu(true).enabled(false)],
            Some(_) => vec![item("Checkout"), item("Rename…")],
        };
        items.into_iter().map(ListEntry::Item).collect()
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
                opened("With badges", move |bounds, window, cx| {
                    open_list(None, badges(cx), bounds.bottom_left(), style, window, say_choice, cx);
                }),
                opened("With next steps", |bounds, window, cx| {
                    let origin = window.bounds().origin + bounds.bottom_left();
                    PopupChain::open_groups(steps, origin, window, say_choice, cx);
                }),
                list("Empty", None, style, Vec::new),
            ],
        )]
    })
}

pub fn action_info(_: &mut Window, cx: &mut App) -> Content {
    let popups = cx.new(|cx| ActionInfoPopups::new(Default::default(), cx));
    let shows = move |name: &'static str, size: PopupSize, infos: fn() -> Vec<ActionInfo>| {
        let popups = popups.clone();
        opened(name, move |_, window, cx| {
            popups.update(cx, |popups, cx| {
                popups.close(cx);
                popups.set_options(ActionInfoOptions { size, ..popups.options() }, cx);
                popups.show(infos(), window, cx);
            });
        })
    };
    fn with_shortcuts() -> Vec<ActionInfo> {
        vec![
            ActionInfo::new("Go to Line:Column", None),
            ActionInfo::new("⌘L", Some("macOS".into())),
            ActionInfo::new("Ctrl+G", Some("Win/Linux".into())),
        ]
    }
    let popups = [("Small", PopupSize::Small), ("Medium", PopupSize::Medium), ("Large", PopupSize::Large)];
    Content::new(move |_, _| {
        let mut shown: Vec<_> = popups.iter().map(|&(name, size)| shows(name, size, with_shortcuts)).collect();
        shown.push(shows("Without a shortcut", PopupSize::Medium, || vec![ActionInfo::new("Bookmarks", None)]));
        vec![section("Presentation popups", shown).note(
            "What was just done, for an audience. They fade out unless the mouse is over them, can be dragged, and have a menu after the last \
             one while the mouse is over them.",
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
    let linked = |text: &'static str, warning: bool, cx: &mut App, check: fn(&str) -> Option<&'static str>| {
        cx.new(|cx| {
            let mut field = Checked::new(text, warning, check, cx);
            field.tooltip = field.tooltip.on_link(|link, _, cx| say(format!("Followed {link}"), cx));
            field
        })
    };
    let short = linked("abc", false, cx, |text| {
        let message = "Message is too short.<br/>Should contain at least 5 symbols. 8 is preferred <a href=\"#rules\">check rules.</a>";
        (text.chars().count() < 5).then_some(message)
    });
    let number = linked("abc", true, cx, |text| {
        let message =
            "Warning, expecting a number.<br/>Visit the <a href=\"#one\">information link</a><br/>Or <a href=\"#two\">another link</a>";
        text.parse::<i32>().is_err().then_some(message)
    });
    let long = linked("main", false, cx, |text| {
        let message = "The name of the branch is taken by another one that was made earlier today, so pick a different one or \
            <a href=\"#other\">have a look at the other branch that has it</a> before going on.";
        (text == "main").then_some(message)
    });
    let names = ["main", "feature/login", "release"].map(|text| text_field(text, cx));
    let order = cx.new(|cx| ComboBox::new(["By name", "By date"].map(SharedString::from).to_vec(), 0, cx));
    Content::new(move |window, cx| {
        let field = |id: &'static str, name: &Entity<TextField>, enabled: bool| {
            let add = Extension::action("expui/general/add.svg", HelpTooltip::new("Add"), |_, cx| say("Pressed Add", cx));
            let field = BorderedField::new(name.clone(), 200.).with_extension(add).enabled(enabled);
            div_with_id(id).child(field.tooltip(Some(HelpTooltip::new("What it is called"))))
        };
        let button = |id: &'static str, help: HelpTooltip| help.wrap(div_with_id(id).child(Button::new((id, 0usize), "Rest here")), id);
        let tip = panel.read(cx).size(window, cx);
        let text = "Shows the changes since the last commit, with those that are staged.";
        vec![
            section(
                "Help tooltips",
                vec![
                    rested("Title", button("title", HelpTooltip::new("Refresh"))),
                    rested("Shortcut", button("shortcut", HelpTooltip::new("Refresh").shortcut(Some("⌘R".into())))),
                    rested("Second line", button("appendix", HelpTooltip::new("Add new changes to index").appendix(Some("⌥⌘A".into())))),
                    rested("Description", button("description", HelpTooltip::new("Refresh").description(text))),
                    rested("Link", button("link", HelpTooltip::new("Refresh").description(text).link("Learn more", None))),
                ],
            )
            .note("They show once the mouse rests."),
            section("Context help", vec![rested("Icon", context_help_for("context-help", text, window, cx))])
                .note("It goes beside a setting that needs explaining."),
            section(
                "Of components",
                vec![
                    rested("Field", field("tipped-field", &names[0], true)).mouse_at(100., 17.),
                    rested("Its icon", field("tipped-icon", &names[1], true)).mouse_at(186., 17.),
                    rested("Disabled, its icon", field("tipped-disabled", &names[2], false)).mouse_at(186., 17.),
                    rested("Combo box", tipped("tipped-combo", "How it is sorted", order.clone())),
                    rested("Check box", tipped("tipped-check", "Those in its folders too", CheckBox::new("tipped-box", "Recursive", true))),
                ],
            )
            .note("An icon in a field shows its own tooltip, unless the field is disabled."),
            section("Contents", vec![still("Title alone", div().w(tip.width).h(tip.height).child(panel.clone()))]),
            section(
                "Validation",
                vec![
                    opens("An error", branch.clone()),
                    opens("A warning", case.clone()),
                    opens("An error with a link", short.clone()).then_mouse_at(330., 30.),
                    opens("A warning with links", number.clone()).then_mouse_at(60., 47.),
                    opens("A long error", long.clone()).then_mouse_at(60., 47.),
                ],
            )
            .note("While the field has the focus or the mouse is over it, and its text is wrong. Escape or a press elsewhere hides it."),
        ]
    })
}

fn div_with_id(id: &'static str) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div().id(id)
}
