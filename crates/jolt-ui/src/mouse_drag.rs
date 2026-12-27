//! A press that goes on: following it past the component, and scrolling on by itself while the pointer rests outside of the view
//! (Swing's `Autoscroller`).

use std::time::Duration;

use gpui::{App, Context, DispatchPhase, Entity, IntoElement, MouseMoveEvent, MouseUpEvent, Pixels, Point, Styled, Task, Window, canvas};

/// How often it goes on by itself.
pub(crate) const AUTOSCROLL_DELAY: Duration = Duration::from_millis(100);

/// Where a press has gone.
pub(crate) struct MouseDrag {
    /// In the window.
    pub at: Point<Pixels>,
    /// `JComponent.setAutoscrolls`, on in lists, tables and text components.
    autoscroll: Option<Task<()>>,
}

impl MouseDrag {
    pub fn new(at: Point<Pixels>) -> Self {
        Self { at, autoscroll: None }
    }

    /// The pointer went to `at`. Outside of the view `go_on` is called again and again until it is back, or the drag is dropped.
    pub fn move_to<V: 'static>(
        &mut self,
        at: Point<Pixels>,
        is_inside: bool,
        go_on: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) {
        self.at = at;
        if is_inside {
            self.autoscroll = None;
        } else if self.autoscroll.is_none() {
            self.autoscroll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AUTOSCROLL_DELAY).await;
                    let Ok(()) = this.update(cx, |this, cx| go_on(this, cx)) else { return };
                }
            }));
        }
    }
}

/// The rest of a drag that a press on `view` began, which goes on past it: `dragged` with each move of the pointer, `released` with
/// the button's release. Listened for whenever the view draws, not only once a frame has drawn with a drag under way: a quick click
/// (a trackpad tap) releases before the next frame, and the drag would never end.
pub fn track_drag<V: 'static>(
    view: Entity<V>,
    dragged: impl Fn(&mut V, &MouseMoveEvent, &mut Window, &mut Context<V>) + 'static,
    released: impl Fn(&mut V, &MouseUpEvent, &mut Window, &mut Context<V>) + 'static,
) -> impl IntoElement {
    let listen = move |_, _, window: &mut Window, _: &mut App| {
        let moved = view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                moved.update(cx, |this, cx| dragged(this, event, window, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                view.update(cx, |this, cx| released(this, event, window, cx));
            }
        });
    };
    canvas(|_, _, _| {}, listen).absolute().size_full()
}
