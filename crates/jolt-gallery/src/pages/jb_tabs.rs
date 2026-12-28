//! Tabs with buttons, toolbars and other components around them.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, WeakEntity, Window, div, px, size,
};
use jolt_ui::ActionButton;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::badge::Badge;
use jolt_ui::jb_tabs::{DragOutStage, JbTabs, JbTabsEvent, JbTabsOptions, SideComponent, SidePlacement, TabAction, TabInfo, TabsPosition};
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

fn with_icon(tab: TabInfo, index: usize, _: &WeakEntity<JbTabs>, _: &App) -> TabInfo {
    tab.icon(["expui/general/settings.svg", "expui/general/filter.svg", "expui/general/add.svg"][index % 3])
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

fn detachable(tab: TabInfo, index: usize, tabs: &WeakEntity<JbTabs>, cx: &App) -> TabInfo {
    with_icon(tab, index, tabs, cx).detachable()
}

/// A colored box beside the tabs.
fn component(text: &'static str, width: f32) -> SideComponent {
    SideComponent::new(size(width, 20.), move |room, _, cx| {
        let color = if cx.theme().is_dark() { 0x304050 } else { 0xD0E0F0 };
        let place = div().w(px(room.width)).h(px(room.height)).bg(gpui::rgb(color));
        place.flex().items_center().justify_center().child(text).into_any_element()
    })
}

/// So many tabs, and what the first one's content is focused by.
fn make(count: usize, options: JbTabsOptions, change: Change, cx: &mut App) -> (Entity<JbTabs>, FocusHandle) {
    let tabs = cx.new(|cx| JbTabs::new("jb-tabs", options, cx));
    let mut focus = cx.focus_handle();
    for index in 0..count {
        let name = format!("Tab {}{}", index + 1, if index % 3 == 1 { " longer" } else { "" });
        let content = cx.new(|cx| Text { text: format!("Content {}", index + 1).into(), focus: cx.focus_handle() });
        let inside = content.read(cx).focus.clone();
        if index == 0 {
            focus = inside.clone();
        }
        let tab = TabInfo::new(index.to_string(), name).content(content).focus(inside);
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
    let none = made(0, JbTabsOptions { empty_text: Some("Nothing here".into()), ..Default::default() }, plain);
    let alerts = made(3, Default::default(), with_some_icons);
    for (tabs, index) in [(&last, "8"), (&column_right, "8"), (&crowded, "5")] {
        tabs.update(cx, |tabs, cx| tabs.select(index, false, window, cx));
    }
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
