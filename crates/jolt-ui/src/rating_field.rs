// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/feedback/src/com/intellij/platform/feedback/dialog/components/RatingComponent.kt.

//! Five stars to rate something with (`RatingComponent`). A click gives as many as it is on, and takes them back where they are given
//! already. With the focus, the arrows, Tab and the digits go from star to star, and Enter does what a click does. Tab leaves it from
//! the last star, Shift Tab from the first one.

use gpui::{
    ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, MouseMoveEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};

use crate::dialog::{FocusNextComponent, FocusPreviousComponent};

pub const STARS: usize = 5;
const ICON_SIZE: f32 = 32.;
const ICON_GAP: f32 = 4.;
const LEFT_GAP: f32 = 5.;

/// Another rating was given (`RATING_PROPERTY`), or none any more: 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RatingChanged(pub usize);

pub struct RatingField {
    rating: usize,
    /// The star that the keys are at, from 1.
    at: usize,
    /// How many the mouse is over, while it is over them.
    hovered: Option<usize>,
    left: gpui::Pixels,
    focus: FocusHandle,
}

impl EventEmitter<RatingChanged> for RatingField {}

impl Focusable for RatingField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RatingField {
    pub const WIDTH: f32 = ICON_SIZE * STARS as f32 + ICON_GAP * (STARS as f32 - 2.) + LEFT_GAP;
    pub const HEIGHT: f32 = ICON_SIZE;

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this, _, cx| {
            if this.rating != 0 {
                this.at = this.rating;
            }
            cx.notify();
        })
        .detach();
        cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
        Self { rating: 0, at: 1, hovered: None, left: px(0.), focus }
    }

    /// How many stars are given; 0 for none yet.
    pub fn rating(&self) -> usize {
        self.rating
    }

    pub fn set_rating(&mut self, rating: usize, cx: &mut Context<Self>) {
        self.rating = rating.min(STARS);
        cx.notify();
    }

    /// `ratingFromPoint`, from the element's left.
    fn stars_to(x: f32) -> usize {
        ((x / (ICON_SIZE + ICON_GAP)) as usize + 1).min(STARS)
    }

    /// Gives `stars`, or none where they are given.
    fn give(&mut self, stars: usize, cx: &mut Context<Self>) {
        self.rating = if self.rating == stars { 0 } else { stars };
        self.at = stars;
        cx.emit(RatingChanged(self.rating));
        cx.notify();
    }

    /// To the star after or before; `false` at the end.
    fn go(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let next = if forward { self.at + 1 } else { self.at - 1 };
        let is_there = (1..=STARS).contains(&next);
        if is_there {
            self.at = next;
            cx.notify();
        }
        is_there
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let is_tab =
            keystroke.key == "tab" && keystroke.modifiers == gpui::Modifiers { shift: keystroke.modifiers.shift, ..Default::default() };
        if is_tab {
            let forward = !keystroke.modifiers.shift;
            if !self.go(forward, cx) {
                if forward { window.focus_next(cx) } else { window.focus_prev(cx) }
            }
            return cx.stop_propagation();
        }
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "left" => _ = self.go(false, cx),
            "right" => _ = self.go(true, cx),
            "enter" => self.give(self.at, cx),
            digit => match digit.parse() {
                Ok(star) if (1..=STARS).contains(&star) => {
                    self.at = star;
                    cx.notify();
                }
                _ => return,
            },
        }
        cx.stop_propagation();
    }
}

impl Render for RatingField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.hovered.unwrap_or(self.rating);
        let at = Some(self.at).filter(|_| self.focus.is_focused(window));
        let stars = (1..=STARS).map(|star| {
            let icon = match (star <= shown, at == Some(star)) {
                (false, false) => "expui/ide/feedbackRating.svg",
                (true, false) => "expui/ide/feedbackRatingOn.svg",
                (false, true) => "expui/ide/feedbackRatingFocused.svg",
                (true, true) => "expui/ide/feedbackRatingFocusedOn.svg",
            };
            let left = (star as f32 - 1.) * ICON_SIZE + (star as f32 - 2.) * ICON_GAP + LEFT_GAP;
            div().absolute().top_0().left(px(left)).child(crate::icon(icon).size(px(ICON_SIZE)))
        });
        let this = cx.entity();
        div()
            .id("rating-field")
            .track_focus(&self.focus.clone().tab_stop(true))
            .relative()
            .flex_none()
            .w(px(Self::WIDTH))
            .h(px(Self::HEIGHT))
            .child(
                canvas(move |bounds, _, cx| this.update(cx, |this, _| this.left = bounds.left()), |_, _, _, _| {}).absolute().size_full(),
            )
            .children(stars)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &FocusNextComponent, _, cx| {
                if !this.go(true, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPreviousComponent, _, cx| {
                if !this.go(false, cx) {
                    cx.propagate();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, window, cx| {
                this.hovered = over.then(|| Self::stars_to(f32::from(window.mouse_position().x - this.left)));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let hovered = Some(Self::stars_to(f32::from(event.position.x - this.left)));
                if this.hovered != hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                // Enter is a click for gpui too; `key` has dealt with it, and the space bar does nothing here.
                if matches!(event, ClickEvent::Keyboard(_)) {
                    return;
                }
                window.focus(&this.focus, cx);
                this.give(Self::stars_to(f32::from(event.position().x - this.left)), cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[gpui::test]
    fn stars_are_given_and_taken_back(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (field, mut cx) = cx.add_window_view(|window, cx| RatingField::new(window, cx));
        let cx = &mut cx;
        let given: Rc<RefCell<Vec<usize>>> = Default::default();
        let told = given.clone();
        cx.update(|_, cx| cx.subscribe(&field, move |_, event: &RatingChanged, _| told.borrow_mut().push(event.0)).detach());
        // The gap before a star is its own one's, the one after it the next one's.
        for x in [1., 36., 72., 176., 176.] {
            cx.simulate_click(gpui::point(px(x), px(10.)), gpui::Modifiers::default());
        }
        assert_eq!(given.take(), [1, 2, 3, 5, 0]);
        // The keys start where the last click was.
        cx.simulate_keystrokes("left left enter");
        assert_eq!(given.take(), [3]);
        cx.simulate_keystrokes("enter 5 right enter 1 left enter tab tab enter shift-tab enter");
        assert_eq!(given.take(), [0, 5, 1, 3, 2]);
        cx.simulate_keystrokes("cmd-4 enter");
        assert_eq!(given.take(), [0]);
    }
}
