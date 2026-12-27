// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionButton.java (processMouseEvent, getPopState)
// - platform/platform-api/src/com/intellij/ui/components/labels/LinkLabel.java (MyMouseHandler)
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (isCloseClick)

//! Presses with the mouse: which button counts, how a button looks while one goes on, and what ends it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, DispatchPhase, Div, ElementId, Hitbox, HitboxBehavior, Hsla, InteractiveElement, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, RenderOnce, SharedString, Stateful, Styled,
    WeakEntity, Window, canvas,
};

/// Keeps a press with another button than the left one from moving the focus: Swing's buttons and lists only take it with that one.
pub fn left_focuses<E: InteractiveElement>(element: E) -> E {
    element.on_any_mouse_down(|event, window, _| {
        if event.button != MouseButton::Left {
            window.prevent_default();
        }
    })
}

/// A press that is a click if the button is let go near it (`ClickListener`).
#[derive(Default)]
pub struct Click(Option<Point<Pixels>>);

impl Click {
    /// `ClickListener.EPS`.
    const EPS: f32 = 4.;

    pub fn press(&mut self, event: &MouseDownEvent) {
        self.0 = Some(event.position);
    }

    pub fn release(&mut self, event: &MouseUpEvent) -> bool {
        let near = |a: Pixels, b: Pixels| f32::from(a - b).abs() < Self::EPS;
        self.0.take().is_some_and(|pressed| near(pressed.x, event.position.x) && near(pressed.y, event.position.y))
    }
}

/// `UIUtil.isCloseClick` of the left button: with Shift it closes things, and does nothing on a button that has nothing to close.
pub fn is_close_click(event: &ClickEvent) -> bool {
    !event.is_keyboard() && event.modifiers().shift
}

/// `UIUtil.isCloseClick`, which counts a press: with the middle button, or with Shift and the left one.
pub fn is_close_press(event: &MouseDownEvent) -> bool {
    closes(event.button, event.modifiers)
}

fn closes(button: MouseButton, modifiers: Modifiers) -> bool {
    button == MouseButton::Middle || button == MouseButton::Left && modifiers.shift
}

type ReleaseHandler = Rc<dyn Fn(&MouseUpEvent, &mut Window, &mut App)>;

/// Hears of a button being let go after a press on the element that it fills. As in Swing the element that was pressed hears of
/// that wherever the mouse is by then, after its own click.
#[derive(IntoElement)]
pub struct Releases {
    id: ElementId,
    counts: fn(MouseButton, Modifiers) -> bool,
    handler: ReleaseHandler,
}

impl Releases {
    /// Of any button (`MouseListener.mouseReleased`).
    pub fn all(id: impl Into<ElementId>, handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), counts: |_, _| true, handler: Rc::new(handler) }
    }

    /// Of the middle one, or of the left one with Shift, which close things (`UIUtil.isCloseClick` of a release).
    pub fn closing(id: impl Into<ElementId>, handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { counts: closes, ..Self::all(id, handler) }
    }
}

impl RenderOnce for Releases {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pressed = window.use_keyed_state((self.id, "pressed"), cx, |_, _| Rc::new(Cell::new(false))).read(cx).clone();
        let (counts, handler) = (self.counts, self.handler);
        let listen = move |_: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, _: &mut App| {
            let released = pressed.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                    pressed.set(true);
                    if counts(event.button, event.modifiers) {
                        window.prevent_default();
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && released.take() && counts(event.button, event.modifiers) && !cx.has_active_drag() {
                    let (handler, event) = (handler.clone(), event.clone());
                    window.defer(cx, move |window, cx| handler(&event, window, cx));
                }
            });
        };
        let listener = canvas(|bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal), listen);
        listener.absolute().top_0().left_0().size_full()
    }
}

/// A press on an action button (`myMouseDown`), and whether the mouse is over the button (`myRollover`).
struct Press {
    over: bool,
}

thread_local! {
    /// The button that is pressed, which keeps the others from showing the mouse over them (`ourGlobalMouseDown`).
    static HELD: RefCell<Option<WeakEntity<Press>>> = const { RefCell::new(None) };
}

/// How an action button looks (`getPopState`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PopState {
    /// No button is pressed: this one shows whether the mouse is over it.
    Free,
    /// The mouse went down on this one and is still over it.
    Pushed,
    /// It left the pressed button, or another one is pressed.
    Normal,
}

impl PopState {
    /// The background of `look`, a part of the button's `group`.
    pub fn paint(self, look: Stateful<Div>, group: SharedString, hovered: Hsla, pushed: Hsla) -> Stateful<Div> {
        match self {
            Self::Free => look.group_hover(group, move |style| style.bg(hovered)),
            Self::Pushed => look.bg(pushed),
            Self::Normal => look,
        }
    }
}

/// Whether an action button ignores a press or a click (`checkSkipPressForEvent`).
pub(crate) fn skips(event: &ClickEvent) -> bool {
    event.modifiers().platform
}

/// Follows the presses on the action button `id`, and says how it looks now.
pub(crate) fn action_press(button: Stateful<Div>, id: &ElementId, window: &mut Window, cx: &mut App) -> (Stateful<Div>, PopState) {
    let press = window.use_keyed_state(ElementId::Name(format!("{id}-press").into()), cx, |_, _| Press { over: false });
    let held = HELD.with_borrow(|held| held.as_ref().and_then(WeakEntity::upgrade));
    let state = match held {
        None => PopState::Free,
        Some(held) if held == press && press.read(cx).over => PopState::Pushed,
        Some(_) => PopState::Normal,
    };
    let listen = move |bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, _: &mut App| {
        let pressed = press.downgrade();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            let counts = event.button == MouseButton::Left && !event.modifiers.platform;
            if phase == DispatchPhase::Bubble && counts && hitbox.is_hovered(window) {
                HELD.set(Some(pressed.clone()));
                _ = pressed.update(cx, |press, _| press.over = true);
                window.refresh();
            }
        });
        let moved = press.downgrade();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || HELD.with_borrow(|held| held.as_ref() != Some(&moved)) {
                return;
            }
            // Its release went to something else, such as a drag of the system's.
            if event.pressed_button != Some(MouseButton::Left) {
                HELD.set(None);
                return window.refresh();
            }
            let over = bounds.contains(&event.position);
            let was_over = moved.update(cx, |press, _| std::mem::replace(&mut press.over, over));
            if was_over.is_ok_and(|was_over| was_over != over) {
                window.refresh();
            }
        });
        let released = press.downgrade();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, _| {
            let is_held = || HELD.with_borrow(|held| held.as_ref() == Some(&released));
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left && is_held() {
                HELD.set(None);
                window.refresh();
            }
        });
    };
    let place = |bounds, window: &mut Window, _: &mut App| window.insert_hitbox(bounds, HitboxBehavior::Normal);
    (button.child(canvas(place, listen).absolute().top_0().left_0().size_full()), state)
}

/// Lets a press go once the mouse leaves `link`, so that coming back with it doesn't click (`LinkLabel.disableUnderline`,
/// `HyperlinkLabel.processMouseEvent`). Tells whether the press that is now let go stayed.
pub(crate) fn ends_outside(link: Stateful<Div>, id: &ElementId, window: &mut Window, cx: &mut App) -> (Stateful<Div>, Rc<Cell<bool>>) {
    let key = ElementId::Name(format!("{id}-stayed").into());
    let stayed = window.use_keyed_state(key, cx, |_, _| Rc::new(Cell::new(true))).read(cx).clone();
    let state = stayed.clone();
    let listen = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
        let pressed = state.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                pressed.set(true);
            }
        });
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
            if phase == DispatchPhase::Capture && event.pressed_button.is_some() && !bounds.contains(&event.position) {
                state.set(false);
            }
        });
    };
    (link.child(canvas(|_, _, _| {}, listen).absolute().top_0().left_0().size_full()), stayed)
}

#[cfg(test)]
mod tests {
    use gpui::{AnyElement, IntoElement, Modifiers, TestAppContext, VisualTestContext, div, point, px};

    use super::*;
    use crate::button::tests::{Host, shown};

    const FIRST: Point<Pixels> = point(px(10.), px(10.));
    const SECOND: Point<Pixels> = point(px(50.), px(10.));
    const OUTSIDE: Point<Pixels> = point(px(300.), px(300.));

    fn side_by_side(children: [AnyElement; 2]) -> AnyElement {
        let [first, second] = children;
        let place = |left, child| div().absolute().left(px(left)).top_0().child(child);
        div().size_full().child(place(0., first)).child(place(40., second)).into_any_element()
    }

    fn drag(cx: &mut VisualTestContext, path: &[Point<Pixels>], button: MouseButton, modifiers: Modifiers) {
        cx.simulate_mouse_down(path[0], button, modifiers);
        path[1..].iter().for_each(|at| cx.simulate_mouse_move(*at, button, modifiers));
        cx.simulate_mouse_up(path[path.len() - 1], button, modifiers);
    }

    /// What `path` with the button held does to the first of two components.
    fn done(
        host: &gpui::Entity<Host>,
        cx: &mut VisualTestContext,
        path: &[Point<Pixels>],
        button: MouseButton,
        modifiers: Modifiers,
    ) -> bool {
        host.update(cx, |host, _| host.done = "");
        drag(cx, path, button, modifiers);
        host.read_with(cx, |host, _| host.done == "First")
    }

    #[gpui::test]
    fn an_action_button_follows_its_press(cx: &mut TestAppContext) {
        let button = |host: &gpui::Entity<Host>, id: &'static str| {
            let host = host.clone();
            let click = move |_: &ClickEvent, _: &mut Window, cx: &mut App| host.update(cx, |host, _| host.done = id);
            crate::ActionButton::new(id, "expui/general/add.svg").on_click(click).into_any_element()
        };
        let (host, mut cx) = shown(move |host, _| side_by_side([button(host, "First"), button(host, "Second")]), cx);
        let cx = &mut cx;
        let held = || HELD.with_borrow(|held| held.as_ref().and_then(WeakEntity::upgrade));
        let left = MouseButton::Left;
        cx.simulate_mouse_down(FIRST, left, Modifiers::none());
        let press = held().expect("the pressed button");
        assert!(press.read_with(cx, |press, _| press.over));
        cx.simulate_mouse_move(SECOND, left, Modifiers::none());
        assert!(held() == Some(press.clone()) && !press.read_with(cx, |press, _| press.over));
        cx.simulate_mouse_move(FIRST, left, Modifiers::none());
        assert!(press.read_with(cx, |press, _| press.over));
        cx.simulate_mouse_up(FIRST, left, Modifiers::none());
        assert!(held().is_none());
        assert_eq!(host.read_with(cx, |host, _| host.done), "First");
        // Coming back to it clicks, and leaving it doesn't.
        assert!(done(&host, cx, &[FIRST, OUTSIDE, FIRST], left, Modifiers::none()));
        assert!(!done(&host, cx, &[FIRST, OUTSIDE], left, Modifiers::none()));
        assert!(!done(&host, cx, &[FIRST], left, Modifiers::command()));
        assert!(done(&host, cx, &[FIRST], left, Modifiers::shift()));
        cx.simulate_mouse_down(FIRST, MouseButton::Right, Modifiers::none());
        assert!(held().is_none());
        // One whose release went elsewhere is let go by the next move.
        cx.simulate_mouse_down(FIRST, left, Modifiers::none());
        cx.simulate_mouse_move(FIRST, None, Modifiers::none());
        assert!(held().is_none());
    }

    #[gpui::test]
    fn a_link_lets_a_press_go_outside(cx: &mut TestAppContext) {
        let link = |host: &gpui::Entity<Host>, id: &'static str| {
            let host = host.clone();
            crate::link_label::LinkLabel::new(id, "Link").on_click(move |_, _, cx| host.update(cx, |host, _| host.done = id))
        };
        let plain = move |host: &gpui::Entity<Host>, _: &gpui::FocusHandle| {
            side_by_side([link(host, "First").into_any_element(), link(host, "Second").action().into_any_element()])
        };
        let (host, mut cx) = shown(plain, cx);
        let cx = &mut cx;
        let (left, none) = (MouseButton::Left, Modifiers::none());
        assert!(done(&host, cx, &[FIRST], left, none));
        assert!(!done(&host, cx, &[FIRST, OUTSIDE, FIRST], left, none));
        assert!(done(&host, cx, &[FIRST], left, none));
        // An action link is a button.
        drag(cx, &[SECOND, OUTSIDE, SECOND], left, none);
        assert_eq!(host.read_with(cx, |host, _| host.done), "Second");
    }

    #[gpui::test]
    fn only_the_left_button_focuses_a_button(cx: &mut TestAppContext) {
        let focuses = |button| {
            move |cx: &mut VisualTestContext, focus: &gpui::FocusHandle| {
                cx.update(|window, cx| window.blur(cx));
                drag(cx, &[point(px(20.), px(15.))], button, Modifiers::none());
                cx.update(|window, _| focus.is_focused(window))
            }
        };
        let kept: Rc<RefCell<Option<gpui::FocusHandle>>> = Rc::default();
        let keep = kept.clone();
        let content = move |_: &gpui::Entity<Host>, focus: &gpui::FocusHandle| {
            *keep.borrow_mut() = Some(focus.clone());
            crate::button::Button::new("button", "A button").focus_handle(focus.clone()).into_any_element()
        };
        let (_, mut cx) = shown(content, cx);
        let cx = &mut cx;
        let focus = kept.borrow().clone().expect("the button's focus");
        assert!(focuses(MouseButton::Left)(cx, &focus));
        assert!(!focuses(MouseButton::Right)(cx, &focus));
        assert!(!focuses(MouseButton::Middle)(cx, &focus));
    }
}
