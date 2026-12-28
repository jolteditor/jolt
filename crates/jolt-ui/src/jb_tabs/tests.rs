use std::cell::RefCell;

use gpui::{
    AppContext as _, Entity, IntoElement, Modifiers, MouseButton, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, div, point, px,
};

use super::*;

/// The tabs, 400 by 120, and what they told.
struct Host {
    tabs: Entity<JbTabs>,
    heard: Rc<RefCell<Vec<String>>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(div().w(px(400.)).h(px(120.)).child(self.tabs.clone()))
    }
}

/// Tabs "1", "2" and so on, the first of them selected.
fn tabs(count: usize, options: JbTabsOptions, cx: &mut TestAppContext) -> (Entity<JbTabs>, Entity<Host>, VisualTestContext) {
    cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
    let (host, mut cx) = cx.add_window_view(|_, cx| {
        let tabs = cx.new(|cx| JbTabs::new("tabs", options, cx));
        for id in 1..=count {
            tabs.update(cx, |tabs, cx| tabs.add(TabInfo::new(id.to_string(), format!("Tab {id}")), cx));
        }
        let heard = Rc::<RefCell<Vec<String>>>::default();
        let told = heard.clone();
        cx.subscribe(&tabs, move |_, _, event, _| {
            let name = |id: &Option<SharedString>| id.clone().unwrap_or("none".into());
            told.borrow_mut().push(match event {
                JbTabsEvent::Selected { old, new } => format!("{} to {}", name(old), name(new)),
                JbTabsEvent::Removed(id) => format!("removed {id}"),
                JbTabsEvent::Moved(id) => format!("moved {id}"),
                JbTabsEvent::CloseClicked(id) => format!("close {id}"),
                JbTabsEvent::SideLimit(limit) => format!("limit {limit}"),
                JbTabsEvent::DraggedOut { id, stage, .. } => format!("{id} out {stage:?}"),
            });
        })
        .detach();
        Host { tabs, heard }
    });
    cx.run_until_parked_with_frame();
    let tabs = cx.update(|_, cx| host.read(cx).tabs.clone());
    host.read_with(&cx, |host, _| host.heard.borrow_mut().clear());
    (tabs, host, cx.clone())
}

/// The tabs in their order with the selected one in brackets, and what was told since the last time.
fn state(tabs: &Entity<JbTabs>, host: &Entity<Host>, cx: &mut VisualTestContext) -> (String, Vec<String>) {
    cx.run_until_parked_with_frame();
    let written = tabs.read_with(cx, |tabs, _| {
        let selected = tabs.selected().cloned();
        let names = tabs
            .tabs()
            .iter()
            .map(|tab| if Some(tab.id()) == selected.as_ref() { format!("[{}]", tab.id()) } else { tab.id().to_string() });
        names.collect::<Vec<_>>().join(" ")
    });
    (written, host.read_with(cx, |host, _| std::mem::take(&mut *host.heard.borrow_mut())))
}

fn heard(events: &[&str]) -> Vec<String> {
    events.iter().map(|event| event.to_string()).collect()
}

/// The middle of a tab.
fn middle(tabs: &Entity<JbTabs>, id: &str, cx: &mut VisualTestContext) -> Point<Pixels> {
    tabs.read_with(cx, |tabs, _| tabs.label_bounds(id).expect("a label").center())
}

#[gpui::test]
fn the_nearest_tab_follows_a_removed_one(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(3, Default::default(), cx);
    let cx = &mut cx;
    let remove = |select: &str, id: &str, cx: &mut VisualTestContext| {
        tabs.update_in(cx, |tabs, window, cx| tabs.change_selection(select, false, window, cx));
        state(&tabs, &host, cx);
        tabs.update_in(cx, |tabs, window, cx| tabs.remove(id, window, cx));
        state(&tabs, &host, cx)
    };
    assert_eq!(remove("2", "2", cx), ("[1] 3".into(), heard(&["2 to 1", "removed 2"])));
    assert_eq!(remove("1", "1", cx), ("[3]".into(), heard(&["1 to 3", "removed 1"])));
    assert_eq!(remove("3", "3", cx), (String::new(), heard(&["removed 3"])));
}

#[gpui::test]
fn the_first_tab_follows_a_hidden_one_and_the_nearest_a_disabled_one(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(4, Default::default(), cx);
    let cx = &mut cx;
    let change = |select: &str, change: fn(TabInfo) -> TabInfo, cx: &mut VisualTestContext| {
        tabs.update_in(cx, |tabs, window, cx| {
            tabs.change_selection(select, false, window, cx);
            tabs.update_tab(select, change, window, cx);
        });
        state(&tabs, &host, cx)
    };
    assert_eq!(change("3", |tab| tab.enabled(false), cx), ("1 [2] 3 4".into(), heard(&["1 to 3", "3 to 2"])));
    assert_eq!(change("4", |tab| tab.hidden(true), cx), ("[1] 2 3 4".into(), heard(&["2 to 4", "4 to 1"])));
    // Around the end, past the hidden and the disabled one.
    tabs.update_in(cx, |tabs, window, cx| tabs.select_next(false, window, cx));
    assert_eq!(state(&tabs, &host, cx).0, "1 [2] 3 4");
    tabs.update_in(cx, |tabs, window, cx| tabs.select_next(true, window, cx));
    assert_eq!(state(&tabs, &host, cx).0, "[1] 2 3 4");
}

#[gpui::test]
fn a_pinned_tab_goes_to_the_first_place_among_the_others(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(4, Default::default(), cx);
    let cx = &mut cx;
    tabs.update_in(cx, |tabs, window, cx| tabs.update_tab("3", |tab| tab.pinned(true), window, cx));
    assert_eq!(state(&tabs, &host, cx).0, "3 2 [1] 4");
    tabs.update(cx, |tabs, cx| tabs.set_options(|options| options.alphabetical = true, cx));
    let shown = tabs.read_with(cx, |tabs, _| tabs.shown().into_iter().map(|index| tabs.tabs[index].id.to_string()).collect::<Vec<_>>());
    assert_eq!(shown, ["3", "1", "2", "4"]);
}

#[gpui::test]
fn a_tab_is_selected_as_the_button_goes_up_over_it(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(3, Default::default(), cx);
    let cx = &mut cx;
    let (first, second) = (middle(&tabs, "1", cx), middle(&tabs, "2", cx));
    cx.simulate_mouse_down(second, MouseButton::Left, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx), ("[1] 2 3".into(), heard(&[])));
    cx.simulate_mouse_up(second, MouseButton::Left, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx), ("1 [2] 3".into(), heard(&["1 to 2"])));
    cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(second, MouseButton::Left, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx), ("1 [2] 3".into(), heard(&[])));
    for modifiers in [Modifiers::control(), Modifiers::alt(), Modifiers::command()] {
        cx.simulate_click(first, modifiers);
        assert_eq!(state(&tabs, &host, cx), ("1 [2] 3".into(), heard(&[])));
    }
    // The owner decides about these.
    cx.simulate_click(first, Modifiers::shift());
    cx.simulate_mouse_down(first, MouseButton::Middle, Modifiers::default());
    cx.simulate_mouse_up(first, MouseButton::Middle, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx), ("1 [2] 3".into(), heard(&["close 1", "close 1"])));
}

#[gpui::test]
fn a_dragged_tab_changes_places_with_those_it_covers(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(3, JbTabsOptions { draggable: true, ..Default::default() }, cx);
    let cx = &mut cx;
    let (first, third) = (middle(&tabs, "1", cx), middle(&tabs, "3", cx));
    let to = |x: Pixels, cx: &mut VisualTestContext| cx.simulate_mouse_move(point(x, first.y), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
    to(first.x + px(6.), cx);
    to(first.x + px(12.), cx);
    to(third.x + px(3.), cx);
    let (order, told) = state(&tabs, &host, cx);
    assert_eq!((order.as_str(), told), ("2 3 [1]", heard(&[])));
    cx.simulate_mouse_up(third, MouseButton::Left, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx), ("2 3 [1]".into(), heard(&["moved 1"])));
    // Across the row it stays in it, unless it may be dragged out.
    let across = |cx: &mut VisualTestContext| {
        let at = middle(&tabs, "2", cx);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        for y in [10., 40., 80.] {
            cx.simulate_mouse_move(at + point(px(0.), px(y)), MouseButton::Left, Modifiers::default());
        }
        cx.simulate_mouse_up(at + point(px(0.), px(80.)), MouseButton::Left, Modifiers::default());
        state(&tabs, &host, cx)
    };
    assert_eq!(across(cx), ("2 3 [1]".into(), heard(&["moved 2"])));
    tabs.update_in(cx, |tabs, window, cx| tabs.update_tab("2", |tab| tab.detachable(), window, cx));
    let (order, told) = across(cx);
    assert_eq!((order.as_str(), told.first().map(String::as_str)), ("2 3 [1]", Some("2 out Started")));
    assert_eq!(told.last().map(String::as_str), Some("2 out Finished"));
}

#[gpui::test]
fn the_divider_changes_how_wide_tabs_at_a_side_are(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(3, JbTabsOptions { position: TabsPosition::Right, ..Default::default() }, cx);
    let cx = &mut cx;
    tabs.update_in(cx, |tabs, window, cx| tabs.update_tab("1", |tab| tab.with_text("Longer".repeat(50)), window, cx));
    cx.run_until_parked_with_frame();
    let left = |cx: &mut VisualTestContext| tabs.read_with(cx, |tabs, _| tabs.label_bounds("1").unwrap().left());
    // As wide as they get.
    assert_eq!(left(cx), px(100.));
    let at = |x: f32| point(px(x), px(100.));
    cx.simulate_mouse_down(at(100.), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(at(250.), MouseButton::Left, Modifiers::default());
    cx.run_until_parked_with_frame();
    assert_eq!(left(cx), px(250.));
    cx.simulate_mouse_up(at(250.), MouseButton::Left, Modifiers::default());
    assert_eq!(state(&tabs, &host, cx).1, heard(&["limit 150"]));
}

#[gpui::test]
fn past_the_end_the_next_tab_is_one_of_the_tabs_around(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(2, Default::default(), cx);
    let cx = &mut cx;
    let inner = tabs.update_in(cx, |tabs, window, cx| {
        let inner = cx.new(|cx| JbTabs::new("inner", Default::default(), cx));
        inner.update(cx, |inner, cx| ["a", "b"].map(|id| inner.add(TabInfo::new(id, id), cx)));
        tabs.add_nested(&inner, cx);
        let content = inner.clone();
        tabs.update_tab("1", |tab| tab.content(content), window, cx);
        inner
    });
    let next = |forward: bool, cx: &mut VisualTestContext| {
        inner.update_in(cx, |inner, window, cx| inner.select_next(forward, window, cx));
        cx.run_until_parked_with_frame();
        (state(&tabs, &host, cx).0, inner.read_with(cx, |inner, _| inner.selected().cloned().unwrap()))
    };
    assert_eq!(next(true, cx), ("[1] 2".into(), "b".into()));
    // Without a focus from before, the tabs inside start over.
    assert_eq!(next(true, cx), ("1 [2]".into(), "a".into()));
}

#[gpui::test]
fn an_alert_blinks_and_stays(cx: &mut TestAppContext) {
    let (tabs, _, mut cx) = tabs(2, Default::default(), cx);
    let cx = &mut cx;
    let shown = |cx: &mut VisualTestContext| tabs.read_with(cx, |tabs, _| tabs.tab("2").unwrap().alert.map(|alert| alert.is_shown));
    tabs.update(cx, |tabs, cx| tabs.fire_alert("2", cx));
    let mut seen = vec![];
    for _ in 0..12 {
        seen.push(shown(cx).unwrap());
        cx.advance_clock(std::time::Duration::from_millis(250));
        cx.run_until_parked_with_frame();
    }
    assert!(seen.contains(&false), "{seen:?}");
    assert_eq!(shown(cx), Some(true));
    tabs.update(cx, |tabs, cx| tabs.stop_alert("2", cx));
    assert_eq!(shown(cx), None);
}

/// The arrow keys on a label with the focus select the next tab that can be, around the ends, and the focus goes along.
#[gpui::test]
fn the_arrow_keys_select_from_a_label(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(4, JbTabsOptions { focusable_tabs: true, ..Default::default() }, cx);
    let cx = &mut cx;
    tabs.update_in(cx, |tabs, window, cx| {
        tabs.update_tab("2", |tab| tab.enabled(false), window, cx);
        let focus = tabs.label_focus().clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked_with_frame();
    for (key, order) in
        [("right", "1 2 [3] 4"), ("right", "1 2 3 [4]"), ("right", "[1] 2 3 4"), ("left", "1 2 3 [4]"), ("left", "1 2 [3] 4")]
    {
        cx.simulate_keystrokes(key);
        assert_eq!(state(&tabs, &host, cx).0, order);
        assert!(tabs.update_in(cx, |tabs, window, _| tabs.label_focus().is_focused(window)));
    }
}

/// As IntelliJ makes room for one from elsewhere (`startDropOver`), which it isn't one of yet.
#[gpui::test]
fn they_make_room_for_a_tab_dragged_over_them(cx: &mut TestAppContext) {
    let (tabs, host, mut cx) = tabs(3, Default::default(), cx);
    let cx = &mut cx;
    let places = |cx: &mut VisualTestContext| {
        cx.run_until_parked_with_frame();
        tabs.read_with(cx, |tabs, _| ["1", "2", "3"].map(|id| f32::from(tabs.label_bounds(id).unwrap().left())))
    };
    let before = places(cx);
    let tab = TabInfo::new("new", "Tab 9");
    let over = |x: f32, y: f32, cx: &mut VisualTestContext| {
        tabs.update(cx, |tabs, cx| tabs.drop_over(&tab, point(px(x), px(y)), cx));
        (tabs.read_with(cx, |tabs, _| (tabs.drop_index(), tabs.drop_side())), places(cx))
    };
    let second = before[1] + 5.;
    let ((index, side), moved) = over(second, 14., cx);
    assert_eq!((index, side, moved[0]), (Some(1), None, before[0]));
    assert!(moved[1] > before[1] && moved[2] - before[2] == moved[1] - before[1]);
    // Over the content they don't.
    assert_eq!(over(200., 70., cx), ((None, Some(drop::DropSide::Center)), before));
    assert_eq!(over(5., 70., cx).0, (None, Some(drop::DropSide::Left)));
    over(second, 14., cx);
    tabs.update(cx, |tabs, cx| tabs.reset_drop_over(cx));
    assert_eq!((places(cx), state(&tabs, &host, cx).0.as_str()), (before, "[1] 2 3"));
}
