// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/Utils.kt (expandActionGroupImpl, addLoadingIcon, runEdtLoop).

//! Menus whose entries depend on what has to be read first, such as what git has of a file. The window goes on meanwhile.

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, DispatchPhase, Entity, MouseDownEvent, Pixels, Point, Subscription, Task, Window, anchored,
    canvas, deferred, div, point, px,
};

use super::{ContextMenu, PopupCallback};
use crate::spinning_icon::SpinningIcon;

/// `actionSystem.popup.progress.icon.delay`.
const ICON_DELAY: Duration = Duration::from_millis(300);
/// `AnimatedIcon.Big`'s size.
const ICON_SIZE: Pixels = px(32.);

/// A menu that will show at `position`.
pub(super) struct Filling {
    window: AnyWindowHandle,
    position: Point<Pixels>,
    icon: Option<Entity<SpinningIcon>>,
    cancel: PopupCallback,
    show: Task<()>,
    /// `isCancellingExpandEvent`: a key, and another window that takes the focus.
    _cancelling: [Subscription; 2],
}

impl ContextMenu {
    /// Has `show` show a menu at `position` once `what` is there. As in IntelliJ, another menu, a press of a key or of the mouse
    /// and leaving the window give it up.
    pub fn fill<V: 'static, T: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        what: impl Future<Output = T> + 'static,
        position: Point<Pixels>,
        show: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let owner = cx.weak_entity();
        let cancel: PopupCallback = Rc::new(move |cx| {
            owner.update(cx, |view, cx| menu(view).filling.take().is_some().then(|| cx.notify())).ok();
        });
        let handle = window.window_handle();
        let on_key = cancel.clone();
        let keys = cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle() == handle {
                on_key(cx);
            }
        });
        let left = cx.observe_window_activation(window, move |view, window, cx| {
            if !window.is_window_active() && menu(view).filling.take().is_some() {
                cx.notify();
            }
        });
        let show = cx.spawn_in(window, async move |view, cx| {
            let late = view.update(cx, |_, cx| {
                cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(ICON_DELAY).await;
                    view.update(cx, |view, cx| {
                        if let Some(filling) = &mut menu(view).filling {
                            filling.icon = Some(cx.new(|_| SpinningIcon::big()));
                            cx.notify();
                        }
                    })
                    .ok();
                })
            });
            let what = what.await;
            drop(late);
            view.update_in(cx, |view, window, cx| {
                // This is the task that it has.
                if let Some(filling) = menu(view).filling.take() {
                    filling.show.detach();
                }
                show(view, what, window, cx);
                cx.notify();
            })
            .ok();
        });
        menu(view).filling = Some(Filling { window: handle, position, icon: None, cancel, show, _cancelling: [keys, left] });
        cx.notify();
    }
}

impl Filling {
    /// Whether a menu is to show in the window.
    pub(super) fn render(&self, window: &Window) -> Option<AnyElement> {
        if self.window != window.window_handle() {
            return None;
        }
        let cancel = self.cancel.clone();
        let presses = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Capture {
                        cancel(cx);
                    }
                });
            },
        );
        // `addLoadingIcon`: its middle is where the menu was asked for.
        let origin = self.position - point(ICON_SIZE / 2., ICON_SIZE / 2.);
        let icon = self.icon.clone().map(|icon| deferred(anchored().position(origin).child(div().size(ICON_SIZE).child(icon))));
        Some(div().absolute().size_0().child(presses.size_0()).children(icon).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::popup_menu::{MenuEntry, MenuItem};

    #[derive(Default)]
    struct Owner {
        menu: ContextMenu,
        answers: Vec<futures::channel::oneshot::Sender<&'static str>>,
        shown: Vec<&'static str>,
    }

    impl Render for Owner {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.menu.render(window)).on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let (answer, read) = futures::channel::oneshot::channel();
                    this.answers.push(answer);
                    let show = |this: &mut Self, read: Result<&'static str, _>, window: &mut Window, cx: &mut Context<Self>| {
                        let Ok(read) = read else { return };
                        this.shown.push(read);
                        let entries = vec![MenuEntry::Item(MenuItem::new(read, read))];
                        ContextMenu::show(this, |this| &mut this.menu, entries, Point::default(), |_, _, _, _| {}, window, cx);
                    };
                    ContextMenu::fill(this, |this| &mut this.menu, read, event.position, show, window, cx);
                }),
            )
        }
    }

    fn press(button: MouseButton, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(point(px(50.), px(50.)), button, Modifiers::none());
        cx.run_until_parked_with_frame();
    }

    #[gpui::test]
    fn what_the_user_does_next_gives_the_menu_up(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (owner, mut cx) = cx.add_window_view(|_, _| Owner::default());
        let answer = |text: &'static str, cx: &mut VisualTestContext| {
            // Nobody waits for it once the menu is given up.
            let sent = owner.update(cx, |owner, _| owner.answers.pop().expect("a menu").send(text).is_ok());
            cx.run_until_parked_with_frame();
            (sent, owner.read_with(cx, |owner, _| (owner.menu.is_open(), owner.shown.len())))
        };
        press(MouseButton::Right, &mut cx);
        press(MouseButton::Left, &mut cx);
        assert_eq!(answer("pressed", &mut cx), (false, (false, 0)));
        press(MouseButton::Right, &mut cx);
        cx.simulate_keystrokes("a");
        assert_eq!(answer("typed", &mut cx), (false, (false, 0)));
        // Another one takes its place.
        press(MouseButton::Right, &mut cx);
        press(MouseButton::Right, &mut cx);
        assert_eq!(answer("second", &mut cx), (true, (true, 1)));
        assert_eq!(answer("first", &mut cx), (false, (true, 1)));
    }

    #[gpui::test]
    fn an_icon_shows_that_it_takes_long(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (owner, mut cx) = cx.add_window_view(|_, _| Owner::default());
        let has_icon =
            |cx: &mut VisualTestContext| owner.read_with(cx, |owner, _| owner.menu.filling.as_ref().map(|filling| filling.icon.is_some()));
        press(MouseButton::Right, &mut cx);
        assert_eq!(has_icon(&mut cx), Some(false));
        cx.advance_clock(ICON_DELAY);
        cx.run_until_parked_with_frame();
        assert_eq!(has_icon(&mut cx), Some(true));
        owner.update(&mut cx, |owner, _| owner.answers.pop().expect("a menu").send("read").expect("nobody waits"));
        cx.run_until_parked_with_frame();
        assert_eq!((has_icon(&mut cx), owner.read_with(&cx, |owner, _| owner.menu.is_open())), (None, true));
    }
}
