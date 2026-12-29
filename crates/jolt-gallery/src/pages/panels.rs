//! What other components are in.

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, px, size,
};
use jolt_ui::badge::Badge;
use jolt_ui::breadcrumbs::{Breadcrumbs, Crumb, CrumbEffect, CrumbLook};
use jolt_ui::button::Button;
use jolt_ui::content_tab::ContentTab;
use jolt_ui::content_tab_strip::ContentTabStrip;
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_ui::expand_stripe_button::ExpandStripeButton;
use jolt_ui::folding_splitter::{FoldingSplitter, FoldingSplitterEvent};
use jolt_ui::form::text_at;
use jolt_ui::gradient_viewport::GradientEdges;
use jolt_ui::hover::Hover;
use jolt_ui::inline_banner::InlineBanner;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::sliding_panel::{SlidingPanel, SwipeDirection};
use jolt_ui::splitter::Splitter;
use jolt_ui::status_text::{StatusLine, status_lines};
use jolt_ui::tabbed_pane::{PageBorder, Placement, Tab, TabbedPane};
use jolt_ui::text_effect::Effect;
use jolt_ui::text_metrics::{centered, java_string_width};
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::{ActiveTheme as _, FontMetrics, current_theme, fonts, islands_tab};

use super::{CenteredText, kept, set};
use crate::gallery::{Content, say};
use crate::specimen::{clicked, control, hovered, opens, section, still};

pub fn tabs(_: &mut Window, cx: &mut App) -> Content {
    let strip = ContentTabStrip::new(cx);
    let selected = kept(0);
    Content::new(move |_, cx| {
        let theme = cx.theme();
        let height = current_theme::tool_window::header_height(theme);
        let background = current_theme::tool_window::background(theme);
        let header = |tab: ContentTab| div().h(height).bg(background).flex().items_center().child(tab);
        let names = ["Log", "Console", "Update Info: 24 Dec", "Repositories", "Pull Requests"];
        let tabs = names.iter().enumerate().map(|(index, name)| {
            let selected = selected.clone();
            let tab = ContentTab::new(("strip", index), *name).multiple(true).active(true).selected(index == selected.get());
            tab.on_click(move |_, window, _| set(&selected, index, window)).into_any_element()
        });
        let tabs = tabs.collect();
        let strip = strip.render(tabs, Some((selected.get(), selected.get() as u64)), cx);
        let pill = |active: bool, selected: bool, hover: Hover| {
            div().relative().w(px(90.)).h(height).child(islands_tab::pill(height, false, active, selected, None, hover, theme))
        };
        vec![
            section(
                "Tool window tabs",
                vec![
                    control("Selected, active", header(ContentTab::new("active", "Log").selected(true).active(true).multiple(true))),
                    control("Selected, inactive", header(ContentTab::new("inactive", "Log").selected(true).multiple(true))),
                    control("Not selected", header(ContentTab::new("other", "Console").multiple(true))),
                    control("With a counter", header(ContentTab::new("counter", "Problems").counter(12).multiple(true))),
                    control(
                        "Closeable",
                        header(
                            ContentTab::new("closeable", "Update Info")
                                .multiple(true)
                                .closeable(false, |_, _, cx| say("Closed the tab", cx))
                                .on_close_click(|_, _, cx| say("Closed the tab", cx)),
                        ),
                    ),
                    control(
                        "Pinned",
                        header(
                            ContentTab::new("pinned", "Update Info").multiple(true).closeable(true, |_, _, cx| say("Unpinned the tab", cx)),
                        ),
                    ),
                ],
            ),
            section("Row of tabs", vec![still("Too narrow for all", div().w(px(320.)).h(height).bg(background).child(strip))])
                .note("The wheel scrolls it, and the header's button lists the tabs that don't fit."),
            section(
                "Shapes under the tabs",
                vec![
                    still("Selected, active", pill(true, true, Hover::Hidden)),
                    still("Selected, inactive", pill(false, true, Hover::Hidden)),
                    still("Hovered", pill(true, false, Hover::Shown)),
                ],
            ),
        ]
    })
}

pub fn tabbed_panes(_: &mut Window, _: &mut App) -> Content {
    const FEW: [&str; 3] = ["General", "Code Style", "Off"];
    const MANY: [&str; 6] = ["General", "Code Style", "Inspections", "Compiler", "Debugger", "Terminal"];
    let chosen: Vec<_> = [0, 0, 1, 0, 4, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].into_iter().map(kept).collect();
    Content::new(move |_, cx| {
        let tabs = |names: &[&'static str]| names.iter().map(|name| Tab::new(*name)).collect::<Vec<_>>();
        let pane = |id: usize, tabs: Vec<Tab>, width: f32, height: f32, with: &dyn Fn(TabbedPane) -> TabbedPane| {
            let selected = chosen[id].clone();
            let pane = with(TabbedPane::new(("tabbed-pane", id), tabs, selected.get()));
            div().w(px(width)).h(px(height)).child(pane.on_select(move |index, window, _| set(&selected, index, window)))
        };
        let icons = ["expui/general/settings.svg", "expui/general/search.svg", "expui/general/filter.svg"];
        let with_icons = ["General", "Network", "Advanced"].into_iter().zip(icons).map(|(name, icon)| Tab::new(name).icon(icon)).collect();
        let with_badges =
            || vec![Tab::new("Settings"), Tab::new("Feature").icon(Badge::beta(cx)), Tab::new("New Feature").icon(Badge::new_badge(cx))];
        let mut one_off = tabs(&FEW);
        one_off[2] = Tab::new(FEW[2]).enabled(false).tooltip("Not for this project");
        let at = |placement: Placement| move |pane: TabbedPane| pane.placement(placement);
        let around = |pane: TabbedPane| pane.border(PageBorder::Around);
        let none = |pane: TabbedPane| pane.border(PageBorder::None);
        let regular = cx.theme().ui_font_size;
        vec![
            section(
                "Above a page",
                vec![
                    control("A few", pane(0, tabs(&FEW), 320., 100., &|pane| pane)).mouse_at(100., 15.),
                    control("One that can't be chosen", pane(1, one_off, 320., 100., &|pane| pane)).mouse_at(180., 15.),
                    control("Disabled", pane(2, tabs(&FEW), 320., 100., &|pane| pane.enabled(false))).mouse_at(30., 15.),
                    still("With icons", pane(3, with_icons, 320., 100., &|pane| pane)),
                    still("With badges", pane(11, with_badges(), 320., 100., &|pane| pane)),
                    still("With badges, disabled", pane(12, with_badges(), 320., 100., &|pane| pane.enabled(false))),
                ],
            ),
            section(
                "Too many for a row",
                vec![
                    control("In more rows", pane(4, tabs(&MANY), 320., 130., &|pane| pane)).mouse_at(60., 15.),
                    still("Scrolled", pane(5, tabs(&MANY), 320., 100., &|pane| pane.scrolls())),
                    opens("Hidden ones", pane(6, tabs(&MANY), 320., 100., &|pane| pane.scrolls())).mouse_at(304., 20.),
                ],
            )
            .note("The row of the selected tab goes beside the page. The arrow keys go round a row, and from row to row."),
            section(
                "At the other sides",
                vec![
                    still("Left", pane(7, tabs(&FEW), 320., 130., &at(Placement::Left))),
                    still("Right, in two columns", pane(8, tabs(&MANY), 320., 130., &at(Placement::Right))),
                    still("Bottom", pane(9, tabs(&FEW), 320., 130., &at(Placement::Bottom))),
                ],
            ),
            section(
                "Other borders",
                vec![
                    still("Around the page", pane(13, tabs(&FEW), 320., 100., &around)),
                    still("Around the page, scrolled", pane(14, tabs(&MANY), 320., 100., &|pane| around(pane).scrolls())),
                    still("Around the page, left", pane(15, tabs(&FEW), 320., 130., &|pane| around(pane).placement(Placement::Left))),
                    still("Around the page, right", pane(16, tabs(&FEW), 320., 130., &|pane| around(pane).placement(Placement::Right))),
                    still("Around the page, bottom", pane(17, tabs(&FEW), 320., 130., &|pane| around(pane).placement(Placement::Bottom))),
                    still("None", pane(18, tabs(&FEW), 320., 100., &none)),
                    still("None, scrolled", pane(19, tabs(&MANY), 320., 100., &|pane| none(pane).scrolls())),
                    still("None, left", pane(20, tabs(&FEW), 320., 130., &|pane| none(pane).placement(Placement::Left))),
                    still("None, in more rows", pane(21, tabs(&MANY), 320., 130., &none)),
                ],
            )
            .note("Tabs that scroll keep their line without a border."),
            section(
                "Without a page",
                vec![
                    control("A header", pane(10, tabs(&FEW), 240., 40., &|pane| pane.header().font_size(regular).focusable(false)))
                        .mouse_at(100., 15.),
                ],
            )
            .note("Search Everywhere has one, in the regular font size."),
        ]
    })
}

/// A splitter whose lower part folds away, in a box that gets as much higher as that needs.
struct Folding(Entity<FoldingSplitter>, f32);

impl Folding {
    fn new(open: bool, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let [first, second] = [("The first part", false), ("The second part", true)]
                .map(|(text, on_field)| cx.new(|_| CenteredText(text.into(), on_field)));
            let splitter = cx.new(|_| {
                let splitter = FoldingSplitter::new("Diff", first.into(), second.into(), 0.6);
                if open { splitter.open() } else { splitter }
            });
            cx.subscribe(&splitter, |this: &mut Self, _, event, cx| {
                match event {
                    FoldingSplitterEvent::Opened(height) => this.1 += height,
                    FoldingSplitterEvent::Folded(height) => this.1 -= height,
                }
                cx.notify();
            })
            .detach();
            Self(splitter, 200.)
        })
    }
}

impl Render for Folding {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(300.)).h(px(self.1)).child(self.0.clone())
    }
}

pub fn splitter(_: &mut Window, cx: &mut App) -> Content {
    let (across, down) = (kept(0.4), kept(0.5));
    let folding = [false, true].map(|open| Folding::new(open, cx));
    Content::new(move |_, cx| {
        let line = current_theme::window::separator(cx.theme());
        let side = |name: &'static str| div().size_full().flex().items_center().justify_center().child(name);
        let stripe = |id: &'static str, text: &'static str| {
            let width = jolt_ui::action_toolbar::vertical_width(cx.theme());
            let stripe = ExpandStripeButton::new(id, "expui/general/chevronRight.svg", text, width);
            div().h(px(140.)).border_1().border_color(line).child(stripe.on_click(move |_, _, cx| say(format!("Opened {text}"), cx)))
        };
        let split = |id: &'static str, vertical: bool, share: &std::rc::Rc<std::cell::Cell<f32>>| {
            let (proportion, share) = (share.get(), share.clone());
            let split = Splitter::new(id, vertical, proportion, side("First"), side("Second"));
            let split = split.minimum_sizes(40., 40.).on_dragged(move |proportion, cx| {
                share.set(proportion);
                cx.refresh_windows();
            });
            div().w(px(260.)).h(px(140.)).border_1().border_color(line).child(split)
        };
        vec![
            section(
                "Splitters",
                vec![still("Side by side", split("across", false, &across)), still("One over the other", split("down", true, &down))],
            )
            .note("Drag the line, or double-click it for equal halves."),
            section("A part that folds away", vec![still("Folded", folding[0].clone()), still("Open", folding[1].clone())]).note(
                "Click the title to show or hide the lower part. While it shows, drag the line, or double-click it for equal halves.",
            ),
            section(
                "What a folded panel leaves",
                vec![still("Branches", stripe("branches", "Branches")), still("A longer text", stripe("longer", "Text Typed Along"))],
            ),
        ]
    })
}

pub fn sliding_panel(_: &mut Window, cx: &mut App) -> Content {
    const WIDTH: f32 = 480.;
    const HEIGHT: f32 = 160.;
    // A text in the middle of a card, as a label there has it.
    let card = |text: &'static str| {
        move |window: &mut Window, cx: &mut App| {
            let theme = cx.theme();
            let (font, size) = (fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
            let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
            let left = centered(WIDTH, f32::from(java_string_width(text, &font, size, window)));
            let top = metrics.top_for_baseline(metrics.label_baseline(0, HEIGHT as i32));
            let label = div().absolute().left(px(left)).top(top).line_height(metrics.line_height()).whitespace_nowrap();
            let label = label.font(font).text_size(size).text_color(current_theme::window::foreground(theme)).child(text);
            div().relative().w(px(WIDTH)).h(px(HEIGHT)).child(label).into_any_element()
        }
    };
    let mut panel = |change: &dyn Fn(&mut SlidingPanel, &mut Context<SlidingPanel>)| {
        cx.new(|cx| {
            let mut panel = SlidingPanel::default();
            for (id, text) in [("1", "Step 1 of 3"), ("2", "Step 2 of 3"), ("3", "Step 3 of 3")] {
                panel.add(id, card(text), cx);
            }
            change(&mut panel, cx);
            panel
        })
    };
    let still_ones = [
        ("At rest", panel(&|_, _| {})),
        ("Forward", panel(&|panel, cx| panel.hold("2", SwipeDirection::Forward, 0.4, cx))),
        ("Backward", panel(&|panel, cx| panel.hold("3", SwipeDirection::Backward, 0.7, cx))),
    ];
    let (tried, step) = (panel(&|_, _| {}), kept(1));
    Content::new(move |_, cx| {
        let line = current_theme::window::separator(cx.theme());
        let framed = |panel: &Entity<SlidingPanel>| div().w(px(WIDTH)).h(px(HEIGHT)).child(panel.clone());
        let swipe = |id: &'static str, to: i32, direction: SwipeDirection| {
            let (panel, step) = (tried.clone(), step.clone());
            Button::new(id, id).enabled((1..=3).contains(&to)).on_click(move |_, window, cx| {
                step.set(to);
                let done = move |_: &mut Window, cx: &mut App| say(format!("Step {to} is there"), cx);
                panel.update(cx, |panel, cx| panel.swipe(&to.to_string(), direction, done, window, cx));
                cx.refresh_windows();
            })
        };
        let buttons = div().flex().child(swipe("Back", step.get() - 1, SwipeDirection::Backward)).child(swipe(
            "Next",
            step.get() + 1,
            SwipeDirection::Forward,
        ));
        let shown = div().border_1().border_color(line).child(framed(&tried));
        vec![
            section("Sliding panel", still_ones.iter().map(|(name, panel)| still(*name, framed(panel))).collect()),
            section("Try it", vec![still("Steps", div().flex().flex_col().gap(px(8.)).child(shown).child(buttons))]),
        ]
    })
}

pub fn scroll_bars(_: &mut Window, cx: &mut App) -> Content {
    let (vertical, both) = (ScrollHandle::new(), ScrollHandle::new());
    let vertical_bar = scrollbar::for_handle(&vertical, cx);
    let bars = (scrollbar::for_handle(&both, cx), scrollbar::for_handle_horizontal(&both, cx));
    let fading = fading_panes(cx);
    Content::new(move |_, cx| {
        let line = current_theme::window::separator(cx.theme());
        let lines =
            |width: f32| div().w(px(width)).p(px(8.)).children((1..=40).map(|line| div().child(format!("Line {line} of a long text"))));
        let content =
            div().id("lines").size_full().overflow_y_scroll().restrict_scroll_to_axis().track_scroll(&vertical).child(lines(200.));
        let down = scrollbar::vertical_pane(content, &vertical, &vertical_bar, cx).size_full();
        let around = scrollbar::scroll_pane("both", lines(500.), &both, &bars.0, &bars.1, cx).size_full();
        let framed = |pane: gpui::Div| div().w(px(240.)).h(px(140.)).border_1().border_color(line).child(pane);
        let style = match scrollbar::style(cx) {
            scrollbar::Style::Overlay => "The system asks for bars over the content, which show while it scrolls.",
            scrollbar::Style::Legacy => "The system asks for bars beside the content, which always show.",
        };
        vec![
            section("Scroll panes", vec![still("Vertical", framed(down)), still("Both ways", framed(around))])
                .note(format!("{style} JOLT_SCROLLBAR_STYLE=overlay or legacy asks for one of them.")),
            section("Fading edges", fading.iter().map(|pane| still(pane.name, pane.render(cx))).collect())
                .note("Where a pane has more to scroll to, its background can fade in. A header can stay at the top."),
        ]
    })
}

/// A pane whose edges fade.
struct FadingPane {
    name: &'static str,
    width: f32,
    /// How far the top, the right, the bottom and the left fade.
    insets: [f32; 4],
    for_scroll_bars: bool,
    has_header: bool,
    handle: ScrollHandle,
    bars: [Entity<Scrollbar>; 2],
}

fn fading_panes(cx: &mut App) -> Vec<FadingPane> {
    let mut pane = |name, width, insets, for_scroll_bars, has_header, (x, y): (f32, f32)| {
        let handle = ScrollHandle::new();
        handle.set_offset(point(px(-x), px(-y)));
        let bars = [scrollbar::for_handle(&handle, cx), scrollbar::for_handle_horizontal(&handle, cx)];
        FadingPane { name, width, insets, for_scroll_bars, has_header, handle, bars }
    };
    vec![
        pane("Above and below", 240., [10., 0., 10., 0.], true, false, (0., 35.)),
        pane("At the end", 240., [10., 0., 10., 0.], true, false, (0., 660.)),
        pane("Every edge", 400., [10.; 4], true, false, (30., 35.)),
        pane("Not at the bars", 400., [10.; 4], false, false, (30., 35.)),
        pane("Under a header", 240., [5., 0., 0., 0.], true, true, (0., 35.)),
    ]
}

impl FadingPane {
    fn render(&self, cx: &App) -> gpui::Div {
        const LINE: f32 = 20.;
        const LINES: i32 = 40;
        const MARGIN: f32 = 8.;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let text = move |text: String, baseline: i32, cx: &App| text_at(text, MARGIN, baseline, cx.theme().ui_font_size, color, cx);
        let lines = (0..LINES).map(|line| {
            text(format!("Line {} of a long text that goes on", line + 1), metrics.label_baseline(line * LINE as i32, LINE as i32), cx)
        });
        let content = div().relative().w(px(self.width)).h(px(LINES as f32 * LINE)).children(lines);
        let [top, right, bottom, left] = self.insets;
        let edges = GradientEdges::new(gpui::Edges { top, right, bottom, left }, theme.color_or("Panel.background", 0x191A1C));
        let edges = if self.for_scroll_bars { edges.for_scroll_bars() } else { edges };
        let handle = self.handle.clone();
        let header = self.has_header.then_some(move |_: &mut Window, cx: &mut App| {
            let baseline = metrics.label_baseline(2, metrics.height);
            let header = (2 + metrics.height) as f32;
            (handle.offset().y < px(0.)).then(|| (header, text("A header".to_owned(), baseline, cx).into_any_element()))
        });
        let edges = match header {
            Some(header) => edges.with_header(&self.handle, header).into_any_element(),
            None => edges.over(&self.handle).into_any_element(),
        };
        let [vertical, horizontal] = &self.bars;
        let pane = scrollbar::scroll_pane_under(self.name, content, Some(edges), &self.handle, vertical, horizontal, cx);
        div().w(px(240.)).h(px(140.)).child(pane.size_full())
    }
}

pub fn banners(_: &mut Window, _: &mut App) -> Content {
    Content::new(|window, cx| {
        let banner = |id: &'static str, status: Status, text: &'static str| {
            EditorNotificationPanel::new(id, status, text)
                .link("Reload", |_, _, cx| say("Pressed Reload", cx))
                .on_close(|_, _, cx| say("Closed the banner", cx))
        };
        let problem = |id: &'static str| {
            let banner = EditorNotificationPanel::new(id, Status::Warning, "The file has the wrong encoding.")
                .link("Reload", |_, _, cx| say("Pressed Reload", cx))
                .link("Convert", |_, _, cx| say("Pressed Convert", cx));
            let entries = |_: Option<&str>, _: &App| {
                ["Edit inspection settings", "Disable inspection"].map(|text| ListEntry::Item(ListItem::new(text, text))).into()
            };
            banner.gear(entries, |id, cx| say(format!("Chose {id}"), cx))
        };
        let wide = |banner: EditorNotificationPanel| div().w(px(560.)).child(banner);
        let title = |panel: TitlePanel, window: &Window, cx: &App| {
            div().w(px(240.)).h(px(TitlePanel::height(cx))).child(panel.render(240., window, cx))
        };
        vec![
            section(
                "Over an editor",
                vec![
                    still("Information", wide(banner("info", Status::Info, "The file changed on the disk."))),
                    still("Cut off", {
                        let text = "The file changed on the disk, and so did what is shown here.";
                        div().w(px(300.)).child(banner("cut-off", Status::Info, text).flat())
                    }),
                    still("Warning", wide(banner("warning", Status::Warning, "This file is generated. Changes to it will be lost."))),
                    still("From edge to edge", wide(banner("flat", Status::Info, "The file changed on the disk.").flat())),
                    still("With a gear", wide(problem("gear"))),
                    still("With a gear and a cross", { wide(problem("gear-and-cross").on_close(|_, _, cx| say("Closed the banner", cx))) }),
                ],
            ),
            section(
                "Titles of popups",
                vec![
                    still("Active", title(TitlePanel::new("Choose Language", false).active(true), window, cx)),
                    still("Inactive", title(TitlePanel::new("Choose Language", false).active(false), window, cx)),
                ],
            ),
        ]
    })
}

pub fn inline_banners(_: &mut Window, _: &mut App) -> Content {
    const CHANGED: &str = "The file changed on the disk.";
    const KEPT: &str = "The changes are kept until they are committed. Untracked files are kept as well, unless they are ignored.";
    Content::new(|_, _| {
        let press = |what: &'static str| move |_: &mut Window, cx: &mut App| say(format!("Pressed {what}"), cx);
        let banner = |id: &'static str, status: Status, text: &'static str, width: f32| {
            InlineBanner::new(id, status, text, width).on_close(|_, cx| say("Closed the banner", cx))
        };
        let of_status = |name: &'static str, status: Status| {
            still(name, banner(name, status, CHANGED, 360.).button("Reload", press("Reload")).link("Settings", press("Settings")))
        };
        let info = |id: &'static str, text: &'static str| banner(id, Status::Info, text, 360.);
        let items = || (0..3).map(|item| ListEntry::Item(ListItem::new(item.to_string(), format!("Item {item}")))).collect();
        let everything = info("everything", KEPT)
            .gear("Configure", press("Configure"))
            .menu("Options", items(), |id, _, cx| say(format!("Chose Item {id}"), cx))
            .button("Reload", press("Reload"))
            .link("Settings", press("Settings"))
            .link("Learn more", press("Learn more"));
        let more = info("more", CHANGED)
            .link("Reload", press("Reload"))
            .link("Compare with the disk", press("Compare with the disk"))
            .link("Keep the changes", press("Keep the changes"));
        let actions = ["Action 1", "Action 2", "Action 3", "Action 4", "Action 5", "Action 6", "Action 7"];
        let many = actions.into_iter().fold(info("many", CHANGED), |banner, action| banner.link(action, press(action)));
        let long = "Compare the changes with the file on the disk";
        let too_long = banner("too long", Status::Info, CHANGED, 260.).link(long, press(long)).link("Settings", press("Settings"));
        let narrow = banner("narrow", Status::Info, KEPT, 100.).button("Reload", press("Reload")).link("Settings", press("Settings"));
        let linked = "The file is large. <a href=\"https://example.com\">Learn more</a> about the limits.";
        vec![
            section(
                "Statuses",
                vec![
                    of_status("Information", Status::Info),
                    of_status("Information with less weight", Status::InfoMuted),
                    of_status("Success", Status::Success),
                    of_status("Warning", Status::Warning),
                    of_status("Error", Status::Error),
                    of_status("Promo", Status::Promo),
                    of_status("Neutral", Status::NeutralMuted),
                ],
            ),
            section(
                "Contents",
                vec![
                    clicked("Text", info("text", CHANGED)).mouse_at(340., 20.),
                    still("Long text", info("long", KEPT)),
                    hovered("Link in the text", info("linked", linked)).mouse_at(170., 20.),
                    still("Without a close button", info("open", CHANGED).without_close_button().link("Reload", press("Reload"))),
                    still("Without an icon", info("plain", CHANGED).icon(None).link("Reload", press("Reload"))),
                    still("Everything", everything),
                    hovered("More actions than fit", more).mouse_at(258., 46.),
                    still("Many actions", many),
                    still("An action that does not fit", too_long),
                    still("Narrow", narrow),
                    still("Only actions", info("actions", "").button("Reload", press("Reload"))),
                ],
            )
            .note("One is 256 wide at least."),
        ]
    })
}

pub fn empty_text(_: &mut Window, _: &mut App) -> Content {
    Content::new(|window, cx| {
        let line = current_theme::window::separator(cx.theme());
        let owner = size(260., 130.);
        let framed =
            |text: gpui::AnyElement| div().relative().w(px(owner.width)).h(px(owner.height)).border_1().border_color(line).child(text);
        let with_link =
            vec![StatusLine::text("No changes", cx), StatusLine::link("Open the log", |_, cx| say("Pressed Open the log", cx), cx)];
        vec![section(
            "Empty components",
            vec![
                still("Above the center", framed(jolt_ui::status_text::status_text("Nothing to show".into(), owner, true, window, cx))),
                still("In the center", framed(jolt_ui::status_text::status_text("Nothing to show".into(), owner, false, window, cx))),
                still("With a link", framed(status_lines(with_link, owner, true, window, cx))),
            ],
        )]
    })
}

pub fn breadcrumbs(_: &mut Window, _: &mut App) -> Content {
    let chosen = [None, Some(1)].map(kept);
    let marked = [Some(1), Some(1)].map(kept);
    Content::new(move |_, cx| {
        let names = ["Workbench", "render_tabs", "for tab in tabs"];
        let icons = ["expui/nodes/folder.svg", "expui/nodes/class.svg", "expui/nodes/method.svg"];
        let crumbs = |icons_too: bool| {
            let crumb = |(name, icon): (&'static str, &'static str)| {
                let crumb = Crumb::new(name).tooltip(format!("The place {name}"));
                if icons_too { crumb.icon(icon) } else { crumb }
            };
            names.into_iter().zip(icons).map(crumb).collect::<Vec<_>>()
        };
        let theme = cx.theme();
        let background = theme.scheme_attributes("TEXT").and_then(|text| text.background).map(jolt_ui::hsla).unwrap_or_default();
        let of_editor = |id: &'static str, index: usize| {
            let chosen = chosen[index].clone();
            let row = Breadcrumbs::new(id, crumbs(false)).editor_colors(theme).selected(chosen.get());
            let row = row.on_select(move |crumb, window, cx| {
                set(&chosen, Some(crumb), window);
                say(format!("Chose {}", names[crumb]), cx);
            });
            div().bg(background).child(row)
        };
        let row = |id: &'static str, icons: bool| Breadcrumbs::new(id, crumbs(icons));
        let looking = |id: &'static str, crumbs: Vec<(&'static str, CrumbLook)>| {
            let crumbs = crumbs.into_iter().map(|(name, look)| Crumb::new(name).look(move |_| look));
            Breadcrumbs::new(id, crumbs.collect())
        };
        let lines = |id: &'static str| {
            let line = |(name, effect)| {
                (name, CrumbLook { effect: Some((CrumbEffect::Line(effect), gpui::rgb(0x3574F0).into())), ..Default::default() })
            };
            let lines = [
                ("Line", Effect::LineUnderscore),
                ("Bold line", Effect::BoldLineUnderscore),
                ("Wave", Effect::WaveUnderscore),
                ("Bold dots", Effect::BoldDottedUnderscore),
                ("Strikeout", Effect::StrikeThrough),
            ];
            looking(id, lines.map(line).into())
        };
        let framed = |effect, background: Option<u32>| CrumbLook {
            background: background.map(|color| gpui::rgb(color).into()),
            effect: Some((effect, gpui::rgb(0xDB5C5C).into())),
            ..Default::default()
        };
        let boxes = vec![
            ("Box", framed(CrumbEffect::Boxed, None)),
            ("Rounded", framed(CrumbEffect::RoundedBox, None)),
            ("Filled box", framed(CrumbEffect::Boxed, Some(0x4E8052))),
            ("Filled, rounded", framed(CrumbEffect::RoundedBox, Some(0x4E8052))),
        ];
        let font = |bold, italic| CrumbLook { bold, italic, ..Default::default() };
        let fonts =
            vec![("Plain", font(false, false)), ("Bold", font(true, false)), ("Italic", font(false, true)), ("Both", font(true, true))];
        let marked = |id: &'static str, index: usize, color: Option<u32>| {
            let chosen = marked[index].clone();
            let background = color.map(|color| gpui::rgb(color).into());
            let row = Breadcrumbs::new(id, crumbs(false)).marker().selected(chosen.get());
            row.look(move |_| CrumbLook { background, ..Default::default() })
                .on_select(move |crumb, window, _| set(&chosen, Some(crumb), window))
        };
        vec![
            section(
                "Breadcrumbs",
                vec![
                    still("Bold", row("bold", false).bold()),
                    still("Regular", row("regular", false)),
                    still("With icons", row("icons", true)),
                    still("Large", row("large", true).font_size(px(22.))),
                ],
            )
            .note("Those of the settings are bold. The gaps and icons grow with the font."),
            section(
                "As the editor shows them",
                vec![
                    control("None chosen", of_editor("none", 0)).mouse_at(40., 10.),
                    control("One chosen", of_editor("one", 1)).mouse_at(200., 10.),
                ],
            )
            .note("A press chooses a place; those inside it turn paler."),
            section(
                "Effects of a color scheme",
                vec![
                    still("Lines", lines("lines")),
                    still("Large lines", lines("large-lines").font_size(px(22.))),
                    still("Boxes", looking("boxes", boxes)),
                    still("Font styles", looking("fonts", fonts)),
                ],
            ),
            section(
                "Marker lines",
                vec![
                    control("One chosen", marked("marked", 0, None)).mouse_at(20., 10.),
                    control("With a background", marked("marked-background", 1, Some(0x4E8052))).mouse_at(20., 10.),
                ],
            )
            .note("In place of the arrows, a line marks the chosen place and the one under the mouse."),
        ]
    })
}
