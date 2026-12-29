//! While a menu or a popup is open, nothing beside it reacts to the mouse resting on it: no hover colors, tooltips or cursors, in any
//! view. Views have nothing to do for that.
//!
//! IntelliJ goes on with them, as Swing's menus only take the presses.

use std::cell::{Cell, RefCell};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{App, Bounds, Pixels, Point, WindowId};

/// Where nothing is hovered.
struct Resting {
    number: u64,
    windows: Vec<WindowId>,
    /// A part of them that goes on.
    spared: Option<Bounds<Pixels>>,
}

thread_local! {
    static RESTING: RefCell<Vec<Resting>> = const { RefCell::new(Vec::new()) };
    static LAST: Cell<u64> = const { Cell::new(0) };
    static CHANGES: RefCell<Option<mpsc::UnboundedSender<()>>> = const { RefCell::new(None) };
}

/// Held while nothing is hovered in some windows.
pub(crate) struct HoverRest(u64);

impl HoverRest {
    /// In all windows that there are, but for a part of them: those that open from now on belong to what opens.
    pub fn everywhere(spared: Option<Bounds<Pixels>>, cx: &App) -> Self {
        Self::of(cx.windows().iter().map(|window| window.window_id()).collect(), spared)
    }

    pub fn within(window: WindowId) -> Self {
        Self::of(vec![window], None)
    }

    fn of(windows: Vec<WindowId>, spared: Option<Bounds<Pixels>>) -> Self {
        let number = LAST.replace(LAST.get() + 1);
        RESTING.with_borrow_mut(|resting| resting.push(Resting { number, windows, spared }));
        changed();
        Self(number)
    }
}

impl Drop for HoverRest {
    fn drop(&mut self) {
        RESTING.with_borrow_mut(|resting| resting.retain(|resting| resting.number != self.0));
        changed();
    }
}

fn changed() {
    CHANGES.with_borrow(|changes| changes.as_ref().map(|changes| changes.unbounded_send(())));
}

/// Whether something may be hovered at `at` in a window.
fn is_hoverable(window: WindowId, at: Point<Pixels>) -> bool {
    let rests = |resting: &Resting| resting.windows.contains(&window) && !resting.spared.is_some_and(|spared| spared.contains(&at));
    RESTING.with_borrow(|resting| !resting.iter().any(rests))
}

pub(crate) fn init(cx: &mut App) {
    cx.set_hover_filter(is_hoverable);
    let (sender, mut changes) = mpsc::unbounded();
    CHANGES.set(Some(sender));
    // What was hovered shows it until it is drawn again.
    cx.spawn(async move |cx| {
        while changes.next().await.is_some() {
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
    };

    use super::*;
    use crate::list_popup::{ListEntry, ListItem, ListStyle, PopupWindow};
    use crate::popup_window::Owned;

    /// A window that knows whether the mouse is over it.
    #[derive(Default)]
    struct Hovered(bool);

    impl gpui::Render for Hovered {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            use gpui::StatefulInteractiveElement as _;
            div().id("hovered").size_full().on_hover(cx.listener(|this, hovered, _, _| this.0 = *hovered))
        }
    }

    #[gpui::test]
    fn the_owner_of_a_popup_is_not_hovered(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, _| Hovered::default());
        let is_hovered = |x: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(20.)), None, Modifiers::none());
            cx.run_until_parked_with_frame();
            view.read_with(cx, |view, _| view.0)
        };
        assert!(is_hovered(10., &mut cx));
        let popup = cx.update(|window, _| Owned::by(window));
        assert!(!is_hovered(11., &mut cx));
        // One of its own, whose owner goes on.
        let step = cx.update(|window, _| Owned::step_of(window));
        drop(popup);
        assert!(is_hovered(12., &mut cx));
        drop(step);
        let part = cx.update(|_, cx| HoverRest::everywhere(Some(Bounds::new(Point::default(), gpui::size(px(40.), px(40.)))), cx));
        assert!(is_hovered(13., &mut cx));
        assert!(!is_hovered(50., &mut cx));
        drop(part);

        let entries = vec![ListEntry::Item(ListItem::new("one", "One"))];
        let list = cx
            .update(|window, cx| PopupWindow::open(None, entries, ListStyle::actions(), point(px(100.), px(100.)), window, |_, _| {}, cx));
        assert!(!is_hovered(14., &mut cx));
        cx.update(|_, cx| list.close(cx));
        assert!(is_hovered(15., &mut cx));
    }
}
