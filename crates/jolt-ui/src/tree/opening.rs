//! Trees whose rows stand for what the window can show, such as the list of projects.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, FocusHandle, IntoElement as _, Styled as _, Window, px};

use super::{HORIZONTAL_SELECTION_OFFSET, RowCheck, Tree, TreeEvent, TreeId};
use crate::ActiveTheme as _;
use crate::current_theme::tree;

/// See [`Tree::show_opened`] and [`Tree::led_from`].
pub(super) struct Opens<T> {
    pub shown: Option<T>,
    led_from: Option<FocusHandle>,
    /// See [`Tree::set_double_click_toggles`].
    toggles: Option<Rc<RowCheck<T>>>,
}

impl<T: TreeId> Tree<T> {
    /// Makes a tree of what the window can show, `shown` being what it does. A click opens a row, also one that isn't a leaf, as Enter
    /// does ([`super::TreeEvent::Activated`]); it leaves the focus and the selection where they are. The row of `shown` is highlighted. The
    /// selected one is where the keys are, and has a ring while the tree has the focus.
    pub fn show_opened(&mut self, shown: Option<T>, cx: &mut Context<Self>) {
        match &mut self.opens {
            Some(opens) if opens.shown == shown => return,
            Some(opens) => opens.shown = shown,
            None => self.opens = Some(Opens { shown, led_from: None, toggles: None }),
        }
        cx.notify();
    }

    /// The ring shows while `field` has the focus too, for one whose keys go through the rows. After [`Self::show_opened`].
    pub fn led_from(&mut self, field: FocusHandle) {
        if let Some(opens) = &mut self.opens {
            opens.led_from = Some(field);
        }
    }

    /// A double click on these rows expands or collapses them, once its first click has opened them. After [`Self::show_opened`].
    pub fn set_double_click_toggles(&mut self, rows: impl Fn(&T) -> bool + 'static) {
        if let Some(opens) = &mut self.opens {
            opens.toggles = Some(Rc::new(rows));
        }
    }

    /// Does what a click on a row does, the `count`th at that place.
    pub(super) fn opening_click(&mut self, id: T, count: usize, cx: &mut Context<Self>) {
        let toggles = self.opens.as_ref().and_then(|opens| opens.toggles.as_ref()).is_some_and(|toggles| toggles(&id));
        match count {
            2 if toggles => self.toggle(&id, cx),
            3.. if toggles => {}
            _ => cx.emit(TreeEvent::Activated(id)),
        }
    }

    /// Whether a row has the selection's background.
    pub(super) fn is_highlighted(&self, id: &T) -> bool {
        match &self.opens {
            Some(opens) => opens.shown.as_ref() == Some(id),
            None => self.is_selected(id),
        }
    }

    /// Whether a drag from this row takes all selected ones with it.
    pub(super) fn drags_selection(&self, id: &T) -> bool {
        self.opens.is_none() && self.is_selected(id)
    }

    /// The ring around the row that the keys are at, where its highlight would be.
    pub(super) fn lead_ring(&self, id: &T, has_focus: bool, window: &Window, cx: &App) -> Option<AnyElement> {
        let opens = self.opens.as_ref().filter(|_| self.selected.as_ref() == Some(id))?;
        let is_led = |field: &FocusHandle| field.is_focused(window) && window.is_window_active();
        if !has_focus && !opens.led_from.as_ref().is_some_and(is_led) {
            return None;
        }
        let theme = cx.theme();
        let ring = crate::darcula::focus_ring(f32::from(tree::selection_radius(theme)) * 2., theme);
        let side = px(HORIZONTAL_SELECTION_OFFSET);
        Some(ring.top_0().bottom_0().left(side).right(side).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Focusable as _, Modifiers, MouseButton, point};

    use super::super::*;

    #[gpui::test]
    fn a_click_opens_a_row_and_leaves_the_keys_where_they_are(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (tree, mut cx) = cx.add_window_view(|_, cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
            let place = TreeNode::branch("place", vec![TreeNode::leaf("a"), TreeNode::branch("b", vec![TreeNode::leaf("b1")])]);
            tree.set_roots(vec![place], cx);
            tree.set_expanded("place", true, cx);
            tree.show_opened(Some("a"), cx);
            tree.set_dragging(Dragging::rows(crate::row_dragging::RowDrops::new(|_, _, _| false, |_, _, _, _| true)));
            tree
        });
        let cx = &mut cx;
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (events, drops) = (seen.clone(), seen.clone());
        let _subscriptions = cx.update(|_, cx| {
            let events = cx.subscribe(&tree, move |_, event: &TreeEvent<&str>, _| match event {
                TreeEvent::Activated(id) => events.borrow_mut().push(format!("open {id}")),
                TreeEvent::ContextMenu { id, .. } => events.borrow_mut().push(format!("menu {}", id.unwrap_or("none"))),
                _ => {}
            });
            let drops = cx.subscribe(&tree, move |_, drop: &TreeDrop<&str>, _| {
                drops.borrow_mut().push(format!("drop {} {:?} {}", drop.sources.join("+"), drop.place, drop.target));
            });
            (events, drops)
        });
        cx.run_until_parked();
        let place = |row: usize, cx: &mut gpui::VisualTestContext| {
            let layout = tree.read_with(cx, |tree, _| tree.layout());
            point(px(100.), px(layout.inset_top + layout.row_height * (row as f32 + 0.5)))
        };
        let state = |cx: &mut gpui::VisualTestContext| {
            let focused = cx.update(|window, cx| tree.focus_handle(cx).is_focused(window));
            (std::mem::take(&mut *seen.borrow_mut()).join(", "), tree.read_with(cx, |tree, _| tree.selected().copied()), focused)
        };
        // One that isn't a leaf opens too, and doesn't expand.
        let at = place(2, cx);
        cx.simulate_click(at, Modifiers::default());
        assert_eq!(state(cx), ("open b".into(), None, false));
        assert!(!tree.read_with(cx, |tree, _| tree.is_expanded(&"b")));
        // Shift closes things.
        cx.simulate_click(at, Modifiers::shift());
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        assert_eq!(state(cx), ("menu b".into(), None, false));
        // The arrow expands it, and nothing else.
        let arrow = point(px(tree.read_with(cx, |tree, _| tree.layout().control_x(2)) + 8.), at.y);
        cx.simulate_click(arrow, Modifiers::default());
        assert_eq!(state(cx), (String::new(), None, false));
        assert!(tree.read_with(cx, |tree, _| tree.is_expanded(&"b")));
        // So does a double click where the owner says so.
        tree.update(cx, |tree, _| tree.set_double_click_toggles(|&id| id == "b"));
        let double_click = |at: gpui::Point<Pixels>, cx: &mut gpui::VisualTestContext| {
            for click_count in [1, 2] {
                let (button, position, modifiers) = (MouseButton::Left, at, Modifiers::default());
                cx.simulate_event(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false });
                cx.simulate_event(gpui::MouseUpEvent { button, position, modifiers, click_count });
            }
        };
        double_click(at, cx);
        assert_eq!((state(cx).0.as_str(), tree.read_with(cx, |tree, _| tree.is_expanded(&"b"))), ("open b", false));
        double_click(at, cx);
        assert_eq!((state(cx).0.as_str(), tree.read_with(cx, |tree, _| tree.is_expanded(&"b"))), ("open b", true));
        double_click(place(0, cx), cx);
        assert_eq!((state(cx).0.as_str(), tree.read_with(cx, |tree, _| tree.is_expanded(&"place"))), ("open place, open place", true));
        // The keys go through the rows, and Enter does what a click does.
        cx.update(|window, cx| {
            window.focus(&tree.focus_handle(cx), cx);
            tree.update(cx, |tree, cx| tree.select(Some("a"), cx));
        });
        cx.simulate_keystrokes("down enter");
        assert_eq!(state(cx), ("open b".into(), Some("b"), true));
        // A drag takes the row that was pressed, not the one where the keys are, and isn't a click.
        let (from, to) = (place(1, cx), place(3, cx));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(from.x, from.y + px(20.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to + point(px(0.), px(6.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to + point(px(0.), px(6.)), MouseButton::Left, Modifiers::default());
        assert_eq!(state(cx), ("drop a Below b1".into(), Some("b"), true));
    }
}
