// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/DefaultScrollBarUI.kt (Listener)
// - platform/platform-api/src/com/intellij/ui/components/MacScrollBarUI.kt (isAbsolutePositioning)
// - platform/platform-impl/src/com/intellij/util/ui/ButtonlessScrollBarUI.java (createTrackListener)

//! What a mouse button that is held on a scroll bar does: the thumb goes along with the mouse, or the content goes on by pages until
//! the thumb is under it.

use std::time::Duration;

use gpui::{Context, MouseButton, Pixels, Window, px};

use super::{ScrollRange, ScrollTo, convert};

/// Before the second page, and before each one after that (`scrollTimer`).
const FIRST_PAUSE: Duration = Duration::from_millis(300);
const PAUSE: Duration = Duration::from_millis(60);

/// The button held on a bar.
#[derive(Default)]
pub struct Held {
    /// How far into the thumb it holds it.
    drag: Option<f32>,
    paging: Option<Paging>,
}

struct Paging {
    /// Toward the start.
    reversed: bool,
    mouse: f32,
    /// Whether the timer runs. It ends once the thumb is under the mouse, and starts again when the mouse is dragged on.
    runs: bool,
}

impl Held {
    /// Whether the thumb goes along with the mouse.
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The button is let go. True if it held the thumb.
    pub fn release(&mut self) -> bool {
        self.paging = None;
        self.drag.take().is_some()
    }
}

/// Whether a button works on scroll bars: every one but the right one.
pub fn takes(button: MouseButton) -> bool {
    matches!(button, MouseButton::Left | MouseButton::Middle)
}

/// Where a bar's parts start along it, and how long they are.
#[derive(Clone, Copy)]
pub struct Parts {
    pub track: (f32, f32),
    pub thumb: Option<(f32, f32)>,
}

impl Parts {
    /// Whether the thumb is still to go toward the mouse (`isMouseBeforeThumb`, `isMouseAfterThumb`).
    fn is_past_thumb(&self, mouse: f32, reversed: bool) -> bool {
        self.thumb.is_some_and(|(start, length)| if reversed { mouse < start } else { mouse > start + length })
    }
}

/// A bar that the mouse works.
pub trait HeldBar: Sized + 'static {
    fn held(&mut self) -> &mut Held;
    /// Its parts as they were last drawn.
    fn parts(&self, cx: &gpui::App) -> Parts;
    fn scrolled(&self) -> ScrollRange;
    /// How far a page goes (`getBlockIncrement`).
    fn page_length(&self, range: ScrollRange, reversed: bool) -> Pixels;
    fn scroll(&self) -> ScrollTo;
    /// The mouse is about to move the thumb (`onThumbMove`).
    fn thumb_dragged(&mut self, cx: &mut Context<Self>);

    /// A button went down on the bar, at `mouse` along it. Beside the thumb it goes on by a page, or with `jumps` brings the thumb there.
    fn press(&mut self, mouse: f32, parts: Parts, jumps: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.held().release();
        match parts.thumb {
            Some((start, length)) if (start..start + length).contains(&mouse) => self.held().drag = Some(mouse - start),
            Some((_, length)) if jumps => {
                self.held().drag = Some((length / 2.).floor());
                self.drag(mouse, parts, window, cx);
            }
            thumb => {
                let reversed = mouse < thumb.map_or(parts.track.0 + parts.track.1 / 2., |(start, _)| start);
                self.turn_page(reversed, window, cx);
                self.held().paging = Some(Paging { reversed, mouse, runs: true });
                self.keep_paging(window, cx);
            }
        }
    }

    /// The mouse moved with the button down.
    fn drag(&mut self, mouse: f32, parts: Parts, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(paging) = &mut self.held().paging {
            paging.mouse = mouse;
            if !paging.runs && parts.is_past_thumb(mouse, paging.reversed) {
                paging.runs = true;
                self.keep_paging(window, cx);
            }
            return;
        }
        let (Some(offset), Some((_, length))) = (self.held().drag, parts.thumb) else { return };
        let room = parts.track.1 - length;
        let place = (mouse - offset - parts.track.0).clamp(0., room);
        let last = f32::from(self.scrolled().max_offset());
        // `setValueFrom`: the end of the track is the end of the range; elsewhere, proportional.
        let value = if place >= room { last } else { convert(last, place, room) };
        self.thumb_dragged(cx);
        (self.scroll())(px(value), window, cx);
    }

    /// Goes on by a page; false at the end.
    fn turn_page(&mut self, reversed: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let range = self.scrolled();
        let length = self.page_length(range, reversed);
        let target = if reversed { range.offset - length } else { range.offset + length };
        let target = target.clamp(px(0.), range.max_offset());
        if target == range.offset {
            return false;
        }
        (self.scroll())(target, window, cx);
        true
    }

    /// The timer, until the thumb is under the mouse or at its end.
    fn keep_paging(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut pause = FIRST_PAUSE;
            loop {
                cx.background_executor().timer(pause).await;
                pause = PAUSE;
                let more = this.update_in(cx, |this, window, cx| {
                    let parts = this.parts(cx);
                    let Some(paging) = &this.held().paging else { return false };
                    let reversed = paging.reversed;
                    let more = parts.is_past_thumb(paging.mouse, reversed) && this.turn_page(reversed, window, cx);
                    if let Some(paging) = &mut this.held().paging {
                        paging.runs = more;
                    }
                    more
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}
