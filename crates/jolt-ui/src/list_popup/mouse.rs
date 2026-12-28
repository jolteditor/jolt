// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/popup/list/ListPopupImpl.java (MyMouseMotionListener, MyMouseListener, MyList)
// - platform/platform-impl/src/com/intellij/ui/popup/list/InlineActionsUtil.kt (calcButtonIndex)
// - platform/platform-api/src/com/intellij/ui/ListUtil.java (installAutoSelectOnMouseMove)
// - platform/platform-api/src/com/intellij/openapi/ui/popup/PopupChooserBuilder.java (the list's mouse listener)
// - platform/navbar/frontend/src/ui/NavBarListWrapper.java
// - platform/navbar/frontend/src/ui/popup.kt

//! The mouse in a popup's list: it selects rows as it moves over them, and lets go on the selected one to choose it.

use gpui::{App, Bounds, Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point};
use gpui::{Styled as _, WeakEntity, Window};

use super::{ListEntry, ListPopup, ListPopupEvent, SELECTION_INSET, SUBMENU_DELAY, button_width};
use crate::highlight_hover_popup::MouseMovementTracker;

/// The listeners that a list has, by what makes its popup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listeners {
    /// `ListPopupImpl`.
    Popup,
    /// A `PopupChooserBuilder`'s list.
    Chooser,
    /// The navigation bar's (`navBarPopup`).
    NavigationBar,
    /// A combo box's Swing popup (`BasicComboPopup`).
    Swing,
}

/// What the mouse has done over the list.
#[derive(Default)]
pub(super) struct ListMouse {
    /// Where it was last on the screen (`myLastMouseLocation`, `myIsEngaged`): the popup coming up under it selects nothing.
    location: Option<Point<Pixels>>,
    /// The row it selected last (`myLastSelectedIndex`).
    row: Option<usize>,
    /// The selection that a row which can't be selected took away.
    lead: Option<usize>,
    /// The left button went down on the list.
    is_pressed: bool,
    /// Where the next step shows on the screen, and whether the mouse is on its way there.
    child: Option<Bounds<Pixels>>,
    tracker: MouseMovementTracker,
    /// Rows with a next step show it as the mouse rests on them (`setShowSubmenuOnHover`).
    pub(super) shows_steps: bool,
    timer: Option<gpui::Task<()>>,
    /// The popup that this one is a step of, and the item it belongs to there (`myParentValue`).
    pub(super) opener: Option<(WeakEntity<ListPopup>, gpui::SharedString)>,
}

impl ListPopup {
    fn listeners(&self) -> Listeners {
        match &self.style {
            style if style.cells.is_some() => Listeners::NavigationBar,
            style if style.chooser => Listeners::Chooser,
            // Only its list shows whole rows.
            style if style.whole_rows => Listeners::Swing,
            _ => Listeners::Popup,
        }
    }

    /// Where the next step shows, if there is one.
    pub(super) fn set_child(&mut self, child: Option<Bounds<Pixels>>) {
        self.mouse.child = child;
        self.mouse.tracker.reset();
    }

    /// `cancelSubmenuTimer`: what is chosen shows its next step at once.
    pub(super) fn cancel_step_timer(&mut self) {
        self.mouse.timer = None;
    }

    /// `JList.locationToIndex`: the row at `position` in the window, or the one closest to it.
    fn row_at(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let y = f32::from(position.y - self.scroll.bounds().top() - self.scroll.offset().y);
        let cells = self.cells(cx);
        cells.iter().find(|(_, top, height)| y < top + height).or(cells.last()).map(|(index, ..)| *index)
    }

    fn is_selectable(&self, index: usize) -> bool {
        matches!(self.entries.get(index), Some(ListEntry::Item(item)) if item.enabled)
    }

    /// `calcButtonIndex`: the row's button at `position`.
    fn button_at(&self, index: usize, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let Some(ListEntry::Item(item)) = self.entries.get(index) else { return None };
        let to_right = f32::from(self.scroll.bounds().right() - position.x) - SELECTION_INSET;
        let buttons_to_right = (to_right / button_width(cx)) as usize;
        item.buttons.len().checked_sub(buttons_to_right + 1)
    }

    /// `mouseMoved`, without a button.
    fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let location = window.bounds().origin + event.position;
        let before = self.mouse.location.replace(location);
        let Some(row) = self.row_at(event.position, cx) else { return };
        match self.listeners() {
            // An event without a move (`isMouseMoved`).
            Listeners::Popup if before.is_none_or(|before| before == location) => return,
            Listeners::Popup => self.hover_row(row, location, cx),
            Listeners::Swing => self.set_selected(row, cx),
            Listeners::Chooser | Listeners::NavigationBar if before.is_none() || is_selection_button_down(event.modifiers) => return,
            Listeners::Chooser | Listeners::NavigationBar => self.set_selected(row, cx),
        }
        let button = self.button_at(row, event.position, cx).filter(|_| self.is_selectable(row));
        self.select_button(button, cx);
        if self.style.width.is_some() {
            let focused = gpui::Focusable::focus_handle(self, cx).is_focused(window);
            self.expandable.mouse_key(Some(row), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
        // `notifyParentOnChildSelection`: the item this belongs to is selected again.
        if let Some((parent, id)) = self.mouse.opener.clone() {
            cx.defer(move |cx| _ = parent.update(cx, |parent, cx| parent.select_item(&id, cx)));
        }
    }

    fn hover_row(&mut self, row: usize, location: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.is_selectable(row) {
            self.mouse.row = None;
            self.mouse.lead = self.selected.or(self.mouse.lead);
            self.selected = None;
            self.select_button(None, cx);
            return cx.notify();
        }
        let mouse = &mut self.mouse;
        if mouse.row == Some(row) || mouse.child.is_some() && mouse.tracker.is_moving_towards(location, mouse.child) {
            return;
        }
        mouse.row = Some(row);
        self.set_selected(row, cx);
        if !self.mouse.shows_steps {
            return;
        }
        let has_step = matches!(self.entries.get(row), Some(ListEntry::Item(item)) if item.has_step());
        self.mouse.timer = has_step.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SUBMENU_DELAY).await;
                this.update(cx, |this, cx| {
                    if this.mouse.row == Some(row) && this.selected == Some(row) {
                        this.ask_for_step(cx);
                    }
                })
                .ok();
            })
        });
        cx.emit(ListPopupEvent::Hovered);
    }

    /// `onChildSelectedFor`.
    fn select_item(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.entries.iter().position(|entry| matches!(entry, ListEntry::Item(item) if item.id == id)) {
            self.set_selected(index, cx);
        }
    }

    /// `findSelectableIndex`: the row for a press at `row`, looked for away from `lead` where that one can't be selected.
    fn selectable_from(&self, row: usize, lead: Option<usize>, cx: &App) -> Option<usize> {
        let cells: Vec<_> = self.cells(cx).into_iter().map(|(index, ..)| index).collect();
        let size = cells.len() as isize;
        let place = |row: usize| cells.iter().position(|index| *index == row).map_or(-1, |place| place as isize);
        let (at, lead) = (place(row), lead.map_or(-1, place));
        let find = |mut from: isize, stop: isize| {
            while from != stop {
                let row = cells[from as usize];
                if self.is_selectable(row) {
                    return Some(row);
                }
                from += if from > stop { -1 } else { 1 };
            }
            None
        };
        find(at, if at < lead { -1 } else { size }).or_else(|| match (at - lead).abs() {
            // `UISettings.cycleScrolling`.
            1 => find(if at < lead { size - 1 } else { 0 }, at),
            _ => find(at, lead),
        })
    }

    /// `BasicListUI`'s dragging with the left button: the row under the mouse, wherever it goes, is selected and shows.
    fn mouse_dragged(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.modifiers.shift || event.modifiers.secondary(cx) {
            return;
        }
        let Some(row) = self.row_at(event.position, cx) else { return };
        let row = match self.listeners() {
            Listeners::Popup => self.selectable_from(row, self.selected.or(self.mouse.lead), cx),
            _ => Some(row),
        };
        if let Some(row) = row {
            self.set_selected(row, cx);
            if let Some(cell) = self.cells(cx).iter().position(|(item, ..)| *item == row) {
                self.show_rows(cell, cell, cx);
            }
        }
    }

    fn mouse_pressed(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.mouse.is_pressed = event.button == MouseButton::Left;
        let Some(row) = self.row_at(event.position, cx).filter(|_| event.button == MouseButton::Left) else { return };
        // `ListPopupImpl.MyList` keeps a press beside the selected row from its list; the others select the row.
        if self.listeners() != Listeners::Popup && !is_selection_button_down(event.modifiers) {
            self.set_selected(row, cx);
        }
        if self.listeners() == Listeners::NavigationBar && !cfg!(target_os = "windows") && event.click_count == 1 {
            self.mouse.is_pressed = false;
            self.choose(row, Some(event.modifiers), cx);
        }
    }

    fn mouse_released(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.mouse.is_pressed) {
            return;
        }
        let Some(selected) = self.selected else { return };
        let is_chosen = match self.listeners() {
            // `MyList.processMouseEvent`: over another row than the selected one the list doesn't hear of it.
            Listeners::Popup => self.row_at(event.position, cx) == Some(selected),
            Listeners::Chooser => !is_selection_button_down(event.modifiers),
            Listeners::NavigationBar => event.click_count == 1,
            Listeners::Swing => true,
        };
        if is_chosen {
            super::CHOSEN_AT.set(self.screen_bounds.map(|bounds| bounds.origin + event.position));
            self.choose(selected, Some(event.modifiers), cx);
        }
    }

    /// Listens under the rows, over which an icon of a row takes its clicks first.
    pub(super) fn listener(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let listen = move |_: Bounds<Pixels>, hitbox: gpui::Hitbox, window: &mut Window, _: &mut App| {
            let (list, is_over) = (this.clone(), hitbox.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble {
                    let moved = |list: &mut Self, cx: &mut Context<Self>| match event.pressed_button {
                        None if is_over.is_hovered(window) => list.mouse_moved(event, window, cx),
                        Some(MouseButton::Left) if list.mouse.is_pressed => list.mouse_dragged(event, cx),
                        _ => {}
                    };
                    list.update(cx, moved).ok();
                }
            });
            let (list, is_over) = (this.clone(), hitbox);
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble && is_over.is_hovered(window) {
                    list.update(cx, |list, cx| list.mouse_pressed(event, cx)).ok();
                }
            });
            let list = this;
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Bubble && event.button == MouseButton::Left {
                    list.update(cx, |list, cx| list.mouse_released(event, cx)).ok();
                }
            });
        };
        gpui::canvas(|bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal), listen).absolute().inset_0()
    }
}

/// `UIUtil.isSelectionButtonDown`.
fn is_selection_button_down(modifiers: Modifiers) -> bool {
    modifiers.shift || modifiers.control || modifiers.platform
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::list_popup::{InlineButton, ListItem, ListStyle};

    struct Fixture {
        list: Entity<ListPopup>,
        log: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        cx: VisualTestContext,
    }

    const OFF: usize = 4;

    fn entries() -> Vec<ListEntry> {
        let item = |name: &'static str| ListEntry::Item(ListItem::new(name, name));
        vec![
            item("One"),
            item("Two words"),
            ListEntry::Header("Header".into()),
            item("Three"),
            ListEntry::Item(ListItem::new("Off", "Off").enabled(false)),
            item("Four"),
            ListEntry::Item(ListItem { submenu: true, ..ListItem::new("More", "More") }),
        ]
    }

    impl Fixture {
        fn new(entries: Vec<ListEntry>, style: ListStyle, cx: &mut TestAppContext) -> Self {
            cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
            let (list, mut cx) =
                cx.add_window_view(|_, cx| ListPopup::new(Some("Title".into()), entries, cx).with_style(style).with_speed_search());
            let size = cx.update(|window, cx| list.read(cx).size(window, cx));
            cx.simulate_resize(size.map(px));
            cx.update(|window, cx| window.focus(&gpui::Focusable::focus_handle(list.read(cx), cx), cx));
            let log = std::rc::Rc::<std::cell::RefCell<Vec<String>>>::default();
            let events = log.clone();
            cx.update(|_, cx| {
                cx.subscribe(&list, move |list, event: &ListPopupEvent, cx| {
                    events.borrow_mut().push(match event {
                        ListPopupEvent::Chosen(id) => format!("chose {id}"),
                        ListPopupEvent::Step(id) => format!("step of {id}"),
                        ListPopupEvent::More(more) => format!("{} more", more.len()),
                        ListPopupEvent::Hovered => "hovered".into(),
                        ListPopupEvent::Dismissed if list.read(cx).closes_all => "closed all".into(),
                        ListPopupEvent::Dismissed => "closed".into(),
                    })
                })
                .detach()
            });
            let mut fixture = Self { list, log, cx };
            fixture.state();
            fixture
        }

        /// The selected item, the pattern typed and what happened since the last time.
        fn state(&mut self) -> String {
            self.cx.run_until_parked_with_frame();
            let (selected, pattern) = self.list.read_with(&self.cx, |list, _| {
                let pattern = list.speed_search.as_ref().map(|search| search.pattern.clone()).unwrap_or_default();
                (list.selected_id().map_or("nothing".to_owned(), |id| id.to_string()), pattern)
            });
            let pattern = if pattern.is_empty() { pattern } else { format!(" '{pattern}'") };
            let happened: String = self.log.borrow_mut().drain(..).map(|event| format!(", {event}")).collect();
            format!("{selected}{pattern}{happened}")
        }

        /// `down` below the top of an entry's cell, or that much above its bottom.
        fn at(&self, index: usize, down: f32) -> Point<Pixels> {
            self.list.read_with(&self.cx, |list, cx| {
                let area = list.scroll.bounds();
                let (_, top, height) = *list.cells(cx).iter().find(|(entry, ..)| *entry == index).expect("a row");
                let y = if down < 0. { top + height + down } else { top + down };
                point(area.left() + px(40.), area.top() + list.scroll.offset().y + px(y))
            })
        }

        fn over(&mut self, index: usize, down: f32) -> String {
            let at = self.at(index, down);
            self.cx.simulate_mouse_move(at, None, Modifiers::none());
            self.state()
        }

        fn drag(&mut self, to: Point<Pixels>) -> String {
            self.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            self.state()
        }

        fn press(&mut self, button: MouseButton, at: Point<Pixels>, modifiers: Modifiers) -> String {
            self.cx.simulate_mouse_down(at, button, modifiers);
            self.state()
        }

        fn release(&mut self, button: MouseButton, at: Point<Pixels>, modifiers: Modifiers) -> String {
            self.cx.simulate_mouse_up(at, button, modifiers);
            self.state()
        }

        /// Moves to a row and clicks there.
        fn click(&mut self, index: usize, down: f32, button: MouseButton, modifiers: Modifiers) -> String {
            self.over(index, 1.);
            self.over(index, down);
            let at = self.at(index, down);
            self.press(button, at, modifiers);
            self.release(button, at, modifiers)
        }

        fn key(&mut self, key: &str) -> String {
            self.cx.simulate_keystrokes(key);
            self.state()
        }

        fn typed(&mut self, text: &str) -> String {
            self.cx.simulate_input(text);
            self.state()
        }
    }

    /// As in IntelliJ's list popup, given the same events.
    #[gpui::test]
    fn the_mouse_selects_as_it_moves(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        // The popup came up under the mouse.
        assert_eq!(popup.over(1, 5.), "One");
        assert_eq!(popup.over(1, 6.), "Two words");
        // The header is part of the cell below it.
        assert_eq!(popup.over(3, 4.), "Three");
        assert_eq!(popup.over(OFF, 8.), "nothing");
        assert_eq!(popup.over(5, 8.), "Four");
        assert_eq!(popup.over(OFF, 8.), "nothing");
        assert_eq!(popup.click(OFF, 9., MouseButton::Left, Modifiers::none()), "nothing");
        assert_eq!(popup.key("enter"), "nothing");
        assert_eq!(popup.key("down"), "One");
        popup.over(1, 8.);
        popup.over(OFF, 8.);
        assert_eq!(popup.key("up"), "More");
    }

    #[gpui::test]
    fn the_button_let_go_on_the_selected_row_chooses_it(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        let none = Modifiers::none();
        // Without a move the row under the mouse isn't the selected one.
        let four = popup.at(5, 6.);
        assert_eq!(popup.press(MouseButton::Left, four, none), "One");
        assert_eq!(popup.release(MouseButton::Left, four, none), "One");
        assert_eq!(popup.click(3, 4., MouseButton::Left, none), "Three, chose Three");
        assert_eq!(popup.click(0, 6., MouseButton::Middle, none), "One");
        assert_eq!(popup.click(0, 6., MouseButton::Right, none), "One");
        for modifiers in [Modifiers::shift(), Modifiers::command(), Modifiers::alt(), Modifiers::control()] {
            assert_eq!(popup.click(0, 6., MouseButton::Left, modifiers), "One, chose One");
        }
    }

    #[gpui::test]
    fn the_selection_follows_a_drag(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        let none = Modifiers::none();
        let drag = |popup: &mut Fixture, to: &[Point<Pixels>]| {
            popup.over(1, 5.);
            popup.over(1, 6.);
            let from = popup.at(1, 6.);
            popup.press(MouseButton::Left, from, none);
            let states: Vec<_> = to.iter().map(|to| popup.drag(*to)).collect();
            let end = popup.release(MouseButton::Left, to[to.len() - 1], none);
            format!("{}; {end}", states.join("; "))
        };
        let (off, three, above) = (popup.at(OFF, 8.), popup.at(3, -5.), popup.at(0, -300.));
        // Past a row that can't be selected in the direction it goes.
        assert_eq!(drag(&mut popup, &[off, three]), "Four; Three; Three, chose Three");
        // The closest row counts, wherever the mouse is.
        assert_eq!(drag(&mut popup, &[above]), "One; One, chose One");
        assert_eq!(drag(&mut popup, &[three + point(px(700.), px(0.))]), "Three; Three, chose Three");
        // With Shift it stays, and is let go on another row.
        let (one, two) = (popup.at(0, 6.), popup.at(1, 6.));
        popup.over(0, 5.);
        popup.press(MouseButton::Left, one, Modifiers::shift());
        popup.cx.simulate_mouse_move(two, MouseButton::Left, Modifiers::shift());
        assert_eq!(popup.release(MouseButton::Left, two, Modifiers::shift()), "One");
    }

    /// `myLastSelectedIndex`.
    #[gpui::test]
    fn a_key_takes_the_selection_from_the_row_under_the_mouse(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        popup.over(1, 5.);
        popup.over(1, 6.);
        assert_eq!(popup.key("down"), "Three");
        assert_eq!(popup.over(1, 9.), "Three");
        assert_eq!(popup.click(1, 10., MouseButton::Left, Modifiers::none()), "Three");
        assert_eq!(popup.over(0, 9.), "One");
        assert_eq!(popup.over(1, 9.), "Two words");
    }

    #[gpui::test]
    fn the_title_moves_or_closes_it(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        let title = point(px(20.), px(10.));
        let none = Modifiers::none();
        assert_eq!(popup.press(MouseButton::Right, title, none), "One");
        assert_eq!(popup.press(MouseButton::Middle, title, none), "One, closed");
        assert_eq!(popup.press(MouseButton::Left, title, Modifiers::shift()), "One, closed");
    }

    #[gpui::test]
    fn keys_search_and_choose(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        assert_eq!(popup.typed("two w"), "Two words 'two w'");
        assert_eq!(popup.key("shift-backspace"), "Two words 'two '");
        assert_eq!(popup.key("backspace"), "Two words 'two'");
        assert_eq!(popup.key("escape"), "One");
        assert_eq!(popup.key("escape"), "One, closed");
        popup.typed("tw");
        assert_eq!(popup.key("shift-escape"), "One");
        assert_eq!(popup.key("shift-escape"), "One, closed all");
        // Neither starts a search.
        assert_eq!(popup.typed(" "), "One");
        assert_eq!(popup.typed("("), "One");
        for key in ["shift-enter", "cmd-enter", "alt-enter", "ctrl-enter", "shift-down", "alt-down", "tab"] {
            assert_eq!(popup.key(key), "One", "{key}");
        }
        popup.cx.update(|_, cx| cx.write_clipboard(gpui::ClipboardKind::Standard, gpui::ClipboardItem::new_string("thr".into())));
        let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" };
        assert_eq!(popup.key(paste), "Three 'thr'");
    }

    /// The editor's shortcuts for moving and deleting a word, and an item's own.
    #[gpui::test]
    fn shortcuts_of_the_keymap_count(cx: &mut TestAppContext) {
        let shortcut = |id: &str| match id {
            "EditorDeleteToWordStart" => vec!["alt-backspace".to_owned()],
            "EditorDown" => vec!["down".into(), "ctrl-n".into()],
            "EditorLineEnd" => vec!["alt-right".into()],
            "Three" => vec!["ctrl-alt-t".into()],
            "Off" => vec!["ctrl-alt-o".into()],
            _ => Vec::new(),
        };
        cx.update(|cx| cx.set_global(crate::popup_menu::ActionKeystrokes(std::rc::Rc::new(shortcut))));
        let mut popup = Fixture::new(entries(), ListStyle::default(), cx);
        popup.typed("two w");
        assert_eq!(popup.key("alt-backspace"), "Two words 'two '");
        assert_eq!(popup.key("alt-backspace"), "Two words 'two '");
        popup.key("escape");
        assert_eq!(popup.key("ctrl-n"), "Two words");
        assert_eq!(popup.key("alt-right"), "More");
        assert_eq!(popup.key("ctrl-alt-t"), "Three, chose Three");
        assert_eq!(popup.key("ctrl-alt-o"), "Three");
    }

    #[gpui::test]
    fn a_rows_buttons_are_chosen_by_place(cx: &mut TestAppContext) {
        let button =
            |id: &'static str| InlineButton { id: id.into(), icon: "x.svg".into(), text: id.into(), more: Vec::new(), opens_step: false };
        let mut item = ListItem::new("Row", "A row with buttons");
        item.buttons = vec![button("first"), button("second")];
        let mut popup = Fixture::new(vec![ListEntry::Item(ListItem::new("One", "One")), ListEntry::Item(item)], ListStyle::default(), cx);
        let width = popup.cx.update(|_, cx| button_width(cx));
        let right = popup.list.read_with(&popup.cx, |list, _| list.scroll.bounds().right()) - px(SELECTION_INSET);
        for (from_right, chosen) in [(0.5, "second"), (1.5, "first"), (2.5, "Row")] {
            popup.over(1, 5.);
            let at = point(right - px(from_right * width), popup.at(1, 6.).y);
            popup.cx.simulate_mouse_move(at, None, Modifiers::none());
            popup.press(MouseButton::Left, at, Modifiers::none());
            assert_eq!(popup.release(MouseButton::Left, at, Modifiers::none()), format!("Row, chose {chosen}"));
        }
    }

    /// `NonActionsPopupInlineSupport`: such a row is chosen but at its button, which Right presses and which resting on the row stands for.
    #[gpui::test]
    fn a_row_with_a_step_of_its_own_can_be_chosen(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let both = cx.update(|cx| ListItem::new("Both", "Both").with_step(cx));
        let only = ListItem::new("Only", "Only").submenu(true);
        let entries = [ListItem::new("One", "One"), both, only].map(ListEntry::Item);
        let mut popup = Fixture::new(entries.into(), ListStyle::default(), cx);
        let right = popup.list.read_with(&popup.cx, |list, _| list.scroll.bounds().right());
        for (row, from_right, expected) in [
            (1, 60., "Both, chose Both"),
            (1, 34., "Both, step of Both"),
            (1, 9., "Both, step of Both"),
            (2, 60., "Only, chose Only"),
            (2, 20., "Only, chose Only"),
            (0, 20., "One, chose One"),
        ] {
            popup.over(row, 5.);
            let at = point(right - px(from_right), popup.at(row, 6.).y);
            popup.cx.simulate_mouse_move(at, None, Modifiers::none());
            popup.press(MouseButton::Left, at, Modifiers::none());
            assert_eq!(popup.release(MouseButton::Left, at, Modifiers::none()), expected, "{from_right} from the end");
        }
        popup.over(1, 5.);
        popup.over(1, 6.);
        assert_eq!(popup.key("enter"), "Both, chose Both");
        assert_eq!(popup.key("right"), "Both, step of Both");
        popup.over(2, 5.);
        assert_eq!(popup.key("right"), "Only, chose Only");

        popup.list.update(&mut popup.cx, |list, _| list.mouse.shows_steps = true);
        popup.over(1, 5.);
        popup.state();
        popup.cx.advance_clock(SUBMENU_DELAY);
        assert_eq!(popup.state(), "Both, step of Both");
    }

    /// `PopupChooserBuilder`: a press selects, and a modifier keeps the row from being chosen.
    #[gpui::test]
    fn a_chooser_selects_what_is_pressed(cx: &mut TestAppContext) {
        let mut popup = Fixture::new(entries(), ListStyle { chooser: true, ..ListStyle::default() }, cx);
        let four = popup.at(5, 6.);
        assert_eq!(popup.press(MouseButton::Left, four, Modifiers::none()), "Four");
        assert_eq!(popup.release(MouseButton::Left, four, Modifiers::none()), "Four, chose Four");
        assert_eq!(popup.click(0, 6., MouseButton::Left, Modifiers::shift()), "One");
        // Its title moves it only when it is told to.
        assert_eq!(popup.press(MouseButton::Middle, point(px(20.), px(10.)), Modifiers::none()), "One");
    }
}
