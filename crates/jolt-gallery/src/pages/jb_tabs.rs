//! Tabs with buttons, toolbars and other components around them.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Render, SharedString, Styled as _, WeakEntity, Window, div, point, px, size,
};
use jolt_ui::ActionButton;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::badge::Badge;
use jolt_ui::drag_image::{DIALOG_OPACITY, DragLook, DragWindow};
use jolt_ui::form::label_at;
use jolt_ui::jb_tabs::{
    DragOutStage, JbTabs, JbTabsEvent, JbTabsOptions, SideComponent, SidePlacement, TabAction, TabInfo, TabsPosition, TabsTitle,
};
use jolt_ui::text_metrics::{centered, java_string_width};
use jolt_ui::{ActiveTheme as _, FontMetrics};

use crate::gallery::{Content, say};
use crate::specimen::{draggable, focusable, hovered, opens, section, still};

/// A text in the corner, which can have the focus.
struct Text {
    text: SharedString,
    focus: FocusHandle,
}

impl Render for Text {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let text = div().absolute().left(px(10.)).top(px(10.)).line_height(metrics.line_height()).child(self.text.clone());
        div().size_full().relative().track_focus(&self.focus).child(text)
    }
}

/// Changes a tab, told its place and what it is in.
type Change = fn(TabInfo, usize, &WeakEntity<JbTabs>, &App) -> TabInfo;

const ICONS: [&str; 3] = ["expui/general/settings.svg", "expui/general/filter.svg", "expui/general/add.svg"];

fn with_icon(tab: TabInfo, index: usize, _: &WeakEntity<JbTabs>, _: &App) -> TabInfo {
    tab.icon(ICONS[index % 3])
}

/// One that can't be chosen, and one with a color.
fn of_kinds(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    let tab = with_icon(tab, index, tabs, cx);
    match index {
        1 => tab.enabled(false),
        2 => tab.color(gpui::rgba(0x80A0FF60).into()),
        _ => tab,
    }
}

fn with_badge(tab: TabInfo, index: usize, _: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    match index {
        0 => tab.icon(Badge::new_badge(cx)).icon_at_end(),
        2 => tab.icon(Badge::beta(cx)).icon_at_end(),
        _ => tab,
    }
}

fn with_button(tab: TabInfo, _: usize, tabs: &WeakEntity<JbTabs>, _: &App) -> TabInfo {
    let (tabs, id) = (tabs.clone(), tab.id().clone());
    let close = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
        let _ = tabs.update(cx, |tabs, cx| tabs.remove(&id, window, cx));
    };
    tab.action(TabAction::new("Close", "expui/general/closeSmall.svg", close).hovered_icon("expui/general/closeSmallHovered.svg"))
}

fn with_both(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_button(with_icon(tab, index, tabs, cx), index, tabs, cx)
}

fn with_toolbar(tab: TabInfo, _: usize, _: &WeakEntity<JbTabs>, _: &App) -> TabInfo {
    tab.toolbar(|_, _| {
        let button =
            |icon: &'static str, name: &'static str| ActionButton::new(name, icon).tooltip(name).on_click(move |_, _, cx| say(name, cx));
        let buttons = ActionToolbar::new("tab-toolbar").button(button("expui/general/settings.svg", "Settings"));
        buttons.button(button("expui/general/add.svg", "Add"))
    })
}

fn between_components(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_toolbar(tab, index, tabs, cx).fore_side(component("Before", 60.)).side(component("After", 50.))
}

fn between_components_with_button(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_button(between_components(tab, index, tabs, cx), index, tabs, cx)
}

/// All but the last with an icon.
fn with_some_icons(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    if index == 2 { tab } else { with_icon(tab, index, tabs, cx) }
}

fn with_second_disabled(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_icon(tab, index, tabs, cx).enabled(index != 1)
}

fn detachable(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_icon(tab, index, tabs, cx).detachable()
}

/// A colored box beside the tabs.
fn component(text: &'static str, width: f32) -> SideComponent {
    SideComponent::new(size(width, 20.), move |room, window, cx| {
        let theme = cx.theme();
        let color = if theme.is_dark() { 0x304050 } else { 0xD0E0F0 };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let width = java_string_width(text, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        let (x, baseline) = (centered(room.width, f32::from(width)), metrics.label_baseline(0, room.height as i32));
        let label = label_at(text, x, baseline, theme.color_or("Label.foreground", 0xD1D3D9), cx);
        div().relative().w(px(room.width)).h(px(room.height)).bg(gpui::rgb(color)).child(label).into_any_element()
    })
}

/// So many tabs, and what the first one's content is focused by.
fn make(count: usize, options: JbTabsOptions, change: Change, cx: &mut App) -> (Entity<JbTabs>, FocusHandle) {
    make_named("", count, options, change, cx)
}

/// The same with ids that start with `group`, for tabs that go to others.
fn make_named(group: &str, count: usize, options: JbTabsOptions, change: Change, cx: &mut App) -> (Entity<JbTabs>, FocusHandle) {
    let tabs = cx.new(|cx| JbTabs::new("jb-tabs", options, cx));
    let mut focus = cx.focus_handle();
    for index in 0..count {
        let name = format!("Tab {}{}", index + 1, if index % 3 == 1 { " longer" } else { "" });
        let content = cx.new(|cx| Text { text: format!("Content {}", index + 1).into(), focus: cx.focus_handle() });
        let inside = content.read(cx).focus.clone();
        if index == 0 {
            focus = inside.clone();
        }
        let tab = TabInfo::new(format!("{group}{index}"), name).content(content).focus(inside);
        let tab = change(tab, index, &tabs.downgrade(), cx);
        tabs.update(cx, |tabs, cx| tabs.add(tab, cx));
    }
    cx.subscribe(&tabs, |_, event, cx| match event {
        JbTabsEvent::Moved(_) => say("Moved a tab", cx),
        JbTabsEvent::CloseClicked(_) => say("Clicked a tab to close it", cx),
        JbTabsEvent::DraggedOut { stage: DragOutStage::Finished, .. } => say("Dropped a tab elsewhere", cx),
        _ => {}
    })
    .detach();
    (tabs, focus)
}

/// Two groups of tabs, from one of which a tab goes into the other.
struct Across {
    groups: [Entity<JbTabs>; 2],
    image: Option<(Entity<DraggedLabel>, Rc<DragWindow>)>,
}

/// The picture of a tab on its way.
struct DraggedLabel {
    tabs: Entity<JbTabs>,
    tab: TabInfo,
}

impl Render for DraggedLabel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tabs.update(cx, |tabs, cx| tabs.dragged_label(&self.tab, window, cx).1)
    }
}

impl Across {
    fn new(groups: [Entity<JbTabs>; 2], window: &mut Window, cx: &mut Context<Self>) -> Self {
        for tabs in &groups {
            cx.subscribe_in(tabs, window, |this, tabs, event, window, cx| {
                if let JbTabsEvent::DraggedOut { id, at, stage } = event {
                    this.drag(tabs, id, *at, *stage, window, cx);
                }
            })
            .detach();
        }
        Self { groups, image: None }
    }

    fn drag(
        &mut self,
        from: &Entity<JbTabs>,
        id: &str,
        at: Point<Pixels>,
        stage: DragOutStage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = from.read(cx).tab(id).cloned() else { return };
        let over = self.groups.iter().find(|tabs| tabs.read(cx).bounds().is_some_and(|bounds| bounds.contains(&at))).cloned();
        match stage {
            DragOutStage::Started | DragOutStage::Moved => {
                let (size, _) = from.update(cx, |tabs, cx| tabs.dragged_label(&tab, window, cx));
                let origin = at - point((size.width / 2.).floor(), (size.height / 2.).floor());
                if stage == DragOutStage::Started {
                    let label = cx.new(|_| DraggedLabel { tabs: from.clone(), tab: tab.clone() });
                    let look = DragLook { opacity: DIALOG_OPACITY, shadow: false, radius: None };
                    let image = DragWindow::open_at(label.clone(), Bounds::new(origin, size), look, window, cx);
                    self.image = image.map(|image| (label, image));
                    from.update(cx, |tabs, cx| tabs.update_tab(id, |tab| tab.hidden(true), window, cx));
                } else if let Some((_, image)) = &self.image {
                    image.place(window, Bounds::new(origin, size), cx);
                }
                for tabs in &self.groups {
                    tabs.update(cx, |tabs, cx| {
                        if Some(cx.entity_id()) == over.as_ref().map(|over| over.entity_id()) {
                            tabs.drop_over(&tab, at, cx);
                        } else {
                            tabs.reset_drop_over(cx);
                        }
                    });
                }
            }
            DragOutStage::Finished | DragOutStage::Cancelled => {
                self.image = None;
                let place = over.as_ref().filter(|_| stage == DragOutStage::Finished).map(|over| over.read(cx).drop_index());
                for tabs in &self.groups {
                    tabs.update(cx, |tabs, cx| tabs.reset_drop_over(cx));
                }
                from.update(cx, |tabs, cx| tabs.update_tab(id, |tab| tab.hidden(false), window, cx));
                if let Some((over, place)) = over.zip(place) {
                    from.update(cx, |tabs, cx| tabs.remove(id, window, cx));
                    over.update(cx, |tabs, cx| {
                        tabs.insert(place.unwrap_or(tabs.tabs().len()), tab, cx);
                        tabs.select(id, true, window, cx);
                    });
                }
            }
        }
        cx.notify();
    }
}

impl Render for Across {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let [first, second] = self.groups.clone();
        let group = |top: f32, tabs| div().absolute().top(px(top)).left_0().w_full().h(px(75.)).child(tabs);
        div().size_full().relative().child(group(0., first)).child(group(85., second))
    }
}

pub fn jb_tabs(window: &mut Window, cx: &mut App) -> Content {
    let at = |position: TabsPosition| JbTabsOptions { position, ..Default::default() };
    let beside = |vertical: bool, on_tabs: bool, before: bool| JbTabsOptions {
        side: SidePlacement { vertical, on_tabs, before },
        ..Default::default()
    };
    let plain: Change = |tab, _, _, _| tab;
    let (few, focus) = make(3, Default::default(), with_icon, cx);
    let mut made = |count: usize, options: JbTabsOptions, change: Change| make(count, options, change, cx).0;
    let (one, kinds, badges) =
        (made(1, Default::default(), plain), made(3, Default::default(), of_kinds), made(3, Default::default(), with_badge));
    let buttons = made(3, Default::default(), with_button);
    let auto_hide = made(3, JbTabsOptions { hide_actions: true, ..Default::default() }, with_button);
    let [after, above, left_of] =
        [beside(false, true, true), beside(false, false, true), beside(true, true, true)].map(|options| made(3, options, with_toolbar));
    let right_of = made(3, JbTabsOptions { hide_tabs: true, ..beside(true, false, false) }, with_toolbar);
    let around = made(3, Default::default(), between_components);
    let sides = [TabsPosition::Bottom, TabsPosition::Left, TabsPosition::Right].map(|position| made(3, at(position), with_icon));
    let [row, last, popup] = [0; 3].map(|_| made(9, Default::default(), with_icon));
    let crowded = made(9, Default::default(), between_components_with_button);
    let in_rows = |position| JbTabsOptions { single_row: false, ..at(position) };
    let [rows, rows_below] = [TabsPosition::Top, TabsPosition::Bottom].map(|position| made(9, in_rows(position), with_icon));
    let (column, column_right) = (made(9, at(TabsPosition::Left), with_icon), made(9, at(TabsPosition::Right), with_both));
    let [dragged, far] = [0; 2].map(|_| made(4, JbTabsOptions { draggable: true, ..Default::default() }, with_icon));
    let detached = made(4, JbTabsOptions { draggable: true, ..Default::default() }, detachable);
    let hidden = made(3, JbTabsOptions { hide_tabs: true, ..Default::default() }, with_icon);
    let titles = [
        (3, at(TabsPosition::Top)),
        (9, at(TabsPosition::Top)),
        (3, at(TabsPosition::Bottom)),
        (3, at(TabsPosition::Left)),
        (3, at(TabsPosition::Right)),
        (9, in_rows(TabsPosition::Top)),
    ]
    .map(|(count, options)| made(count, options, with_icon));
    let focusable_tabs = made(3, JbTabsOptions { focusable_tabs: true, ..Default::default() }, with_second_disabled);
    let none = made(0, JbTabsOptions { empty_text: Some("Nothing here".into()), ..Default::default() }, plain);
    let alerts = made(3, Default::default(), with_some_icons);
    for (tabs, index) in [(&last, "8"), (&column_right, "8"), (&crowded, "5")] {
        tabs.update(cx, |tabs, cx| tabs.select(index, false, window, cx));
    }
    for tabs in &titles {
        tabs.update(cx, |tabs, cx| tabs.set_title(Some(TabsTitle::new("expui/general/settings.svg", "Title")), cx));
    }
    let groups = ["first", "second"].map(|group| make_named(group, 3, Default::default(), detachable, cx).0);
    let across = cx.new(|cx| Across::new(groups, window, cx));
    let label_focus = focusable_tabs.read(cx).label_focus().clone();
    alerts.update(cx, |tabs, cx| ["1", "2"].map(|id| tabs.fire_alert(id, cx)));
    Content::new(move |_, _| {
        let sized = |tabs: &Entity<JbTabs>, height: f32| div().w(px(400.)).h(px(height)).child(tabs.clone());
        let low = |tabs: &Entity<JbTabs>| sized(tabs, 120.);
        let high = |tabs: &Entity<JbTabs>| sized(tabs, 160.);
        vec![
            section(
                "Above their content",
                vec![
                    focusable("A few", low(&few)).mouse_at(103., 10.).focused_by(focus.clone()),
                    still("One", low(&one)),
                    still("Disabled and colored", low(&kinds)),
                    still("With badges", low(&badges)),
                ],
            )
            .note("For tabs with more around them than a tabbed pane has."),
            section(
                "With actions",
                vec![
                    hovered("Buttons on the tabs", low(&buttons)).mouse_at(62., 14.),
                    hovered("Buttons that show with the pointer over the tab", low(&auto_hide)).mouse_at(20., 14.),
                    still("A toolbar after the tabs", low(&after)),
                    still("A toolbar above the content", low(&above)),
                    still("A toolbar beside the content", low(&left_of)),
                    still("A toolbar beside the content, without tabs", low(&right_of)),
                    still("Components around the tabs", low(&around)),
                ],
            ),
            section(
                "At the other sides",
                vec![
                    hovered("Below", high(&sides[0])).mouse_at(103., 141.),
                    hovered("Left", high(&sides[1])).mouse_at(20., 38.),
                    hovered("Right", high(&sides[2])).mouse_at(296., 38.),
                ],
            ),
            section(
                "Too many",
                vec![
                    still("In a row", low(&row)),
                    still("In a row with the last one selected", low(&last)),
                    still("Between components", low(&crowded)),
                    opens("Hidden ones", low(&popup)).mouse_at(379., 14.),
                    still("In more rows", high(&rows)),
                    still("In more rows below", high(&rows_below)),
                    still("In a column", high(&column)),
                    still("In a column at the right", high(&column_right)),
                ],
            )
            .note("The wheel scrolls the tabs. The button after them lists those that don't fit."),
            section(
                "A title",
                vec![
                    still("Before the tabs", low(&titles[0])),
                    still("Before too many", low(&titles[1])),
                    still("Below", low(&titles[2])),
                    still("Above a column", high(&titles[3])),
                    still("Above a column at the right", high(&titles[4])),
                    still("Before rows", high(&titles[5])),
                ],
            ),
            section("With the focus", vec![focusable("A tab", low(&focusable_tabs)).focused_by(label_focus.clone())])
                .note("With an option Tab goes to the selected tab, and the left and right arrow keys select others."),
            section(
                "Dropping",
                vec![
                    draggable("Into others", div().w(px(400.)).h(px(160.)).child(across.clone()))
                        .mouse_at(110., 14.)
                        .then_mouse_at(120., 99.),
                ],
            )
            .note("Tabs dragged from one group into the other, which makes room for them."),
            section(
                "Others",
                vec![
                    draggable("To drag", low(&dragged)).mouse_at(30., 14.).then_mouse_at(110., 14.),
                    draggable("To drag past others", low(&far)).mouse_at(30., 14.).then_mouse_at(300., 14.),
                    draggable("To drag out", low(&detached)).mouse_at(30., 14.).then_mouse_at(30., 90.),
                    still("Alerts", low(&alerts)),
                    still("Hidden tabs", low(&hidden)),
                    still("No tabs", low(&none)),
                ],
            )
            .note("Dragged tabs change places, or leave the row. The mark of an alert blinks a few times and stays."),
        ]
    })
}
