// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBSlidingPanel.java
// - platform/platform-api/src/com/intellij/ui/JBCardLayout.java

//! Cards of which one shows (`JBSlidingPanel`), such as the steps of a wizard: another one can slide in from a side while the one before
//! slides out at the other.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Task, Window, canvas, div, px,
};

/// `JBCardLayout.mySwipeTime`, and its timer's delay.
const SWIPE_TIME: Duration = Duration::from_millis(200);
const STEP: Duration = Duration::from_millis(10);

/// Where the card that comes in goes (`JBCardLayout.SwipeDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeDirection {
    /// To the left, from the right.
    Forward,
    /// To the right, from the left.
    Backward,
    /// Forward to a card after the one that shows, else backward.
    Auto,
}

type Content = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

struct Card {
    id: SharedString,
    content: Content,
    /// Not of the card itself, but of what in it has the focus.
    focus: FocusHandle,
}

struct Swipe {
    from: SharedString,
    forward: bool,
    /// How much of its time has passed, of 1.
    share: f32,
    _steps: Option<Task<()>>,
}

/// The cards, over all of what it is in. As in a `CardLayout`, that is as large as the largest card, unless it has a size of its own.
#[derive(Default)]
pub struct SlidingPanel {
    cards: Vec<Card>,
    shown: Option<SharedString>,
    swipe: Option<Swipe>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// How many pixels of a card that slides over `width` are in once `share` of the time has passed (`naturalProgress`).
fn offset(share: f32, width: f32) -> f32 {
    let natural = (1. - (std::f64::consts::PI * f64::from(share)).cos()) / 2.;
    (natural * f64::from(width)).trunc() as f32
}

fn goes_forward(direction: SwipeDirection, from: usize, to: usize) -> bool {
    match direction {
        SwipeDirection::Forward => true,
        SwipeDirection::Backward => false,
        SwipeDirection::Auto => from < to,
    }
}

impl SlidingPanel {
    /// Adds a card at the end, or puts it in the place of the one with the same id. The first one shows.
    pub fn add(
        &mut self,
        id: impl Into<SharedString>,
        content: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = id.into();
        let card = Card { id: id.clone(), content: Rc::new(content), focus: cx.focus_handle() };
        match self.position(&id) {
            Some(index) => self.cards[index] = card,
            None => self.cards.push(card),
        }
        self.shown.get_or_insert(id);
        cx.notify();
    }

    /// Takes a card out (`removeLayoutComponent`); the next one shows instead of it (`CardLayout`).
    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.stop();
        let Some(index) = self.position(id) else { return };
        self.cards.remove(index);
        if self.shown.as_ref().is_some_and(|shown| shown == id) {
            self.shown = self.cards.get(index).or(self.cards.first()).map(|card| card.id.clone());
        }
        cx.notify();
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.cards.iter().position(|card| card.id == id)
    }

    /// The card that shows, or that slides in.
    pub fn shown(&self) -> Option<&SharedString> {
        self.shown.as_ref()
    }

    pub fn is_swiping(&self) -> bool {
        self.swipe.is_some()
    }

    /// Ends a swipe where it began (`stopSwipeIfNeeded`): the card that came in goes at once.
    fn stop(&mut self) {
        if let Some(swipe) = self.swipe.take() {
            self.shown = Some(swipe.from);
        }
    }

    /// Shows a card at once.
    pub fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.stop();
        self.finish(id, window, cx);
    }

    /// Shows the card after the one that shows, at once, or the first one after the last.
    pub fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, window, cx);
    }

    /// The one before it, or the last one before the first.
    pub fn previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step(self.cards.len().saturating_sub(1), window, cx);
    }

    fn step(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.stop();
        let Some(index) = self.shown.as_ref().and_then(|shown| self.position(shown)) else { return };
        let id = self.cards[(index + by) % self.cards.len()].id.clone();
        self.finish(&id, window, cx);
    }

    /// Slides to a card (`JBSlidingPanel.swipe`); `on_done` runs once it is there, but not if something else is shown before. While
    /// another one slides in, it starts from the one that slides out.
    pub fn swipe(
        &mut self,
        id: &str,
        direction: SwipeDirection,
        on_done: impl FnOnce(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop();
        cx.notify();
        let Some(to) = self.position(id) else { return };
        let from = self.shown.as_ref().and_then(|shown| self.position(shown)).filter(|&from| from != to);
        let Some(from) = from else {
            self.finish(id, window, cx);
            window.defer(cx, on_done);
            return;
        };
        let forward = goes_forward(direction, from, to);
        let started = cx.background_executor().now();
        let id = self.cards[to].id.clone();
        let target = id.clone();
        let steps = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(STEP).await;
                let passed = cx.background_executor().now() - started;
                if passed >= SWIPE_TIME {
                    break;
                }
                let moved = this.update(cx, |this, cx| {
                    if let Some(swipe) = &mut this.swipe {
                        swipe.share = passed.as_millis() as f32 / SWIPE_TIME.as_millis() as f32;
                    }
                    cx.notify();
                });
                if moved.is_err() {
                    return;
                }
            }
            // The swipe, which this task is part of, goes with it: what is left runs on its own.
            this.update_in(cx, |_, window, cx| {
                cx.defer_in(window, move |this, window, cx| {
                    if this.swipe.is_some() {
                        this.stop();
                        this.finish(&target, window, cx);
                        window.defer(cx, on_done);
                    }
                });
            })
            .ok();
        });
        self.swipe = Some(Swipe { from: self.cards[from].id.clone(), forward, share: 0., _steps: Some(steps) });
        self.shown = Some(id);
    }

    /// As it looks once `share` of the time to slide to a card has passed, of 1, where it stays.
    pub fn hold(&mut self, id: &str, direction: SwipeDirection, share: f32, cx: &mut Context<Self>) {
        self.stop();
        let Some((from, to)) = self.shown.as_ref().and_then(|shown| self.position(shown)).zip(self.position(id)) else { return };
        let forward = goes_forward(direction, from, to);
        self.swipe = Some(Swipe { from: self.cards[from].id.clone(), forward, share, _steps: None });
        self.shown = Some(self.cards[to].id.clone());
        cx.notify();
    }

    /// `CardLayout.show`: the focus goes from a card that hides to what is next in the window, but stays in the one that shows.
    fn finish(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.position(id) else { return };
        if self.shown.as_ref().is_some_and(|shown| shown == id) {
            return;
        }
        let in_cards = |this: &Self, window: &Window, cx: &App| this.cards.iter().position(|card| card.focus.contains_focused(window, cx));
        if in_cards(self, window, cx).is_some_and(|index| index != to) {
            let first = window.focused(cx);
            while in_cards(self, window, cx).is_some() {
                window.focus_next(cx);
                if window.focused(cx) == first {
                    window.blur(cx);
                    break;
                }
            }
        }
        self.shown = Some(self.cards[to].id.clone());
        cx.notify();
    }
}

impl Render for SlidingPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.bounds.get().size.width;
        let x = self.swipe.as_ref().map_or(px(0.), |swipe| px(offset(swipe.share, f32::from(width))));
        // Where a card is, if it shows.
        let place = |id: &SharedString| match &self.swipe {
            Some(Swipe { from, forward, .. }) if id == from => Some(if *forward { -x } else { x }),
            Some(Swipe { forward, .. }) if self.shown.as_ref() == Some(id) => Some(if *forward { width - x } else { x - width }),
            _ => (self.shown.as_ref() == Some(id)).then_some(px(0.)),
        };
        let mut cards = Vec::new();
        for card in &self.cards {
            let content = (card.content)(window, cx);
            let place = place(&card.id);
            let mut element = div().flex().col_start(1).row_start(1).relative().track_focus(&card.focus).child(content);
            element = match place {
                Some(left) => element.left(left),
                // It counts for the size alone, and is out of the mouse's way.
                None => element.invisible().left(-width - px(1.)),
            };
            cards.push(element);
        }
        let bounds = self.bounds.clone();
        let measured = canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().left_0().top_0().size_full();
        div().relative().size_full().overflow_hidden().grid().grid_cols(1).grid_rows(1).child(measured).children(cards)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, point, size};

    use super::*;

    #[test]
    fn a_card_starts_and_ends_slowly() {
        let at = [0., 0.25, 0.5, 0.75].map(|share| offset(share, 480.));
        assert_eq!(at, [0., 70., 239., 409.]);
    }

    struct Host {
        panel: Entity<SlidingPanel>,
        /// In the first card, in the second and after the panel.
        focuses: [FocusHandle; 3],
        places: Rc<RefCell<Vec<(usize, f32)>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.places.borrow_mut().clear();
            let after = div().track_focus(&self.focuses[2]).size(px(10.));
            div().child(div().w(px(200.)).child(self.panel.clone())).child(after)
        }
    }

    fn host(cx: &mut TestAppContext) -> (Entity<Host>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        cx.add_window_view(|_, cx| {
            let places = Rc::new(RefCell::new(Vec::new()));
            let focuses = [0; 3].map(|_| cx.focus_handle().tab_stop(true));
            let panel = cx.new(|_| SlidingPanel::default());
            for (index, height) in [30., 50., 40.].into_iter().enumerate() {
                let (places, focus) = (places.clone(), focuses.get(index).filter(|_| index < 2).cloned());
                let content = move |_: &mut Window, _: &mut App| {
                    let places = places.clone();
                    // Only a card that is drawn paints.
                    let paint = move |bounds: Bounds<Pixels>, _: (), _: &mut Window, _: &mut App| {
                        places.borrow_mut().push((index, f32::from(bounds.left())));
                    };
                    let card = div().w_full().h(px(height)).child(canvas(|_, _, _| {}, paint).size_full());
                    match &focus {
                        Some(focus) => card.track_focus(focus).into_any_element(),
                        None => card.into_any_element(),
                    }
                };
                panel.update(cx, |panel, cx| panel.add(format!("{index}"), content, cx));
            }
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            Host { panel, focuses, places }
        })
    }

    fn swipe(host: &Entity<Host>, id: &'static str, direction: SwipeDirection, done: &Rc<Cell<usize>>, cx: &mut VisualTestContext) {
        let (panel, done) = (host.read_with(cx, |host, _| host.panel.clone()), done.clone());
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.swipe(id, direction, move |_, _| done.set(done.get() + 1), window, cx));
        });
        cx.run_until_parked_with_frame();
    }

    /// The cards that are drawn `ms` later, and where.
    fn after(ms: u64, host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<(usize, f32)> {
        for _ in 0..ms / 10 {
            cx.advance_clock(STEP);
            cx.run_until_parked_with_frame();
        }
        host.read_with(cx, |host, _| host.places.borrow().clone())
    }

    #[gpui::test]
    fn cards_slide_in_and_out(cx: &mut TestAppContext) {
        let (host, mut cx) = host(cx);
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let done = Rc::new(Cell::new(0));
        assert_eq!(after(0, &host, cx), [(0, 0.)]);
        // As high as the highest card.
        let area = host.read_with(cx, |host, cx| host.panel.read(cx).bounds.get());
        assert_eq!(area, Bounds::new(point(px(0.), px(0.)), size(px(200.), px(50.))));

        swipe(&host, "1", SwipeDirection::Forward, &done, cx);
        assert_eq!(after(50, &host, cx), [(0, -29.), (1, 171.)]);
        assert_eq!(after(50, &host, cx), [(0, -99.), (1, 101.)]);
        assert_eq!(done.get(), 0);
        assert_eq!(after(100, &host, cx), [(1, 0.)]);
        assert_eq!(done.get(), 1);

        swipe(&host, "0", SwipeDirection::Auto, &done, cx);
        assert_eq!(after(50, &host, cx), [(0, -171.), (1, 29.)], "back, from the left");
        // It starts over from the card that slid out, and what waited for the other one hears nothing.
        swipe(&host, "2", SwipeDirection::Auto, &done, cx);
        assert_eq!(after(50, &host, cx), [(1, -29.), (2, 171.)]);
        assert_eq!(after(150, &host, cx), [(2, 0.)]);
        assert_eq!(done.get(), 2);

        swipe(&host, "2", SwipeDirection::Forward, &done, cx);
        assert_eq!((after(0, &host, cx), done.get()), (vec![(2, 0.)], 3), "it is there already");
        swipe(&host, "none", SwipeDirection::Forward, &done, cx);
        assert_eq!((after(200, &host, cx), done.get()), (vec![(2, 0.)], 3));
    }

    #[gpui::test]
    fn cards_show_at_once_in_a_circle(cx: &mut TestAppContext) {
        let (host, mut cx) = host(cx);
        let cx = &mut cx;
        let panel = host.read_with(cx, |host, _| host.panel.clone());
        let step = |act: fn(&mut SlidingPanel, &mut Window, &mut Context<SlidingPanel>), cx: &mut VisualTestContext| {
            cx.update(|window, cx| panel.update(cx, |panel, cx| act(panel, window, cx)));
            panel.read_with(cx, |panel, _| panel.shown().cloned().expect("a card").to_string())
        };
        assert_eq!(step(|panel, window, cx| panel.previous(window, cx), cx), "2");
        assert_eq!(step(|panel, window, cx| panel.next(window, cx), cx), "0");
        assert_eq!(step(|panel, window, cx| panel.next(window, cx), cx), "1");
        assert_eq!(step(|panel, _, cx| panel.remove("1", cx), cx), "2");
        assert_eq!(step(|panel, window, cx| panel.show("0", window, cx), cx), "0");
    }

    #[gpui::test]
    fn the_focus_leaves_a_card_that_hides(cx: &mut TestAppContext) {
        let (host, mut cx) = host(cx);
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let done = Rc::new(Cell::new(0));
        let focuses = host.read_with(cx, |host, _| host.focuses.clone());
        let focused = |cx: &mut VisualTestContext| cx.update(|window, _| focuses.iter().position(|focus| focus.is_focused(window)));
        cx.update(|window, cx| window.focus(&focuses[0], cx));
        swipe(&host, "1", SwipeDirection::Forward, &done, cx);
        after(100, &host, cx);
        assert_eq!(focused(cx), Some(0), "it is still there");
        after(100, &host, cx);
        assert_eq!(focused(cx), Some(2));

        // Given to the card that comes in, it stays.
        swipe(&host, "0", SwipeDirection::Backward, &done, cx);
        after(100, &host, cx);
        cx.update(|window, cx| window.focus(&focuses[0], cx));
        after(100, &host, cx);
        assert_eq!(focused(cx), Some(0));
    }
}
