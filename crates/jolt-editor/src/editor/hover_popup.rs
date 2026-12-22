// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/EditorMouseHoverPopupManager.java
// - platform/lang-impl/src/com/intellij/openapi/editor/HoverPopupContext.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (createEditorMouseEvent)
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (getVisibleBestPopupLocation)

//! The message of the problem under the mouse, or at the caret, in a popup.

use std::ops::Range;
use std::time::Duration;

use jolt_ui::highlight_hover_popup::{self, MouseMovementTracker, PopupEvent, ShownPopup};

use super::*;

/// `EditorSettingsExternalizable.TOOLTIPS_DELAY_RANGE`'s initial value.
const TOOLTIPS_DELAY: Duration = Duration::from_millis(500);

/// The popup shown and the one to come.
#[derive(Default)]
pub(super) struct HoverPopups {
    current: Option<Current>,
    /// The popup shows after a while on the problem (`myAlarm`).
    pending: Option<gpui::Task<()>>,
    tracker: MouseMovementTracker,
    /// The mouse has just come into the editor, perhaps as a popup over it closed (`mySkipNextMovement`).
    skip_next_movement: bool,
}

/// `HoverPopupContext` with its popup.
struct Current {
    popup: ShownPopup,
    problem: (Range<usize>, SharedString),
    /// Moving the mouse leaves it (`keepPopupOnMouseMove`).
    keep: bool,
    /// Where the view was: scrolling closes it (`MyVisibleAreaListener`).
    scroll: Point<Pixels>,
    _closing: Vec<gpui::Subscription>,
}

impl Editor {
    /// `handleMouseMoved`.
    pub(super) fn on_hover_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.pending = None;
        if std::mem::take(&mut self.hover.skip_next_movement) || self.hover.current.as_ref().is_some_and(|current| current.keep) {
            return;
        }
        // `getCurrentHintBounds`, with a tolerance around it.
        let tolerance = px((self.metrics(cx).line_height / 3) as f32);
        let target = self.hover.current.as_ref().map(|current| current.popup.bounds.dilate(tolerance));
        if self.hover.tracker.is_moving_towards(window.bounds().origin + event.position, target) {
            return;
        }
        // `isPopupDisabled`: another app, or a popup, has the focus.
        let problem = Some(event)
            .filter(|event| window.is_window_active() && event.pressed_button.is_none() && !event.modifiers.modified())
            .and_then(|event| self.offset_under(event.position, window, cx))
            .and_then(|offset| Some((offset, self.problem_at(offset)?)));
        let Some((offset, problem)) = problem else { return self.close_hover(cx) };
        if self.hover.current.as_ref().is_some_and(|current| current.problem == problem) {
            return;
        }
        self.close_hover(cx);
        self.hover.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TOOLTIPS_DELAY).await;
            this.update_in(cx, |this, window, cx| this.show_info_tooltip(offset, false, window, cx)).ok();
        }));
    }

    /// The mouse came into the editor or left it (`MyEditorMouseEventListener`).
    pub(super) fn on_hover_change(&mut self, inside: &bool, _: &mut Window, _: &mut Context<Self>) {
        self.hover.pending = None;
        self.hover.skip_next_movement = *inside && self.hover.current.is_some();
    }

    /// The offset nearest to `point` if that is over text (`EditorMouseEvent.isOverText`: not past a
    /// line's end by more than half a column).
    fn offset_under(&self, point: Point<Pixels>, window: &Window, cx: &App) -> Option<usize> {
        let (bounds, _) = self.painted.get();
        let gutter = self.gutter(cx);
        if !bounds.contains(&point) || point.x < self.text_left(bounds, &gutter) {
            return None;
        }
        let metrics = self.metrics(cx);
        let line = ((point.y - bounds.origin.y + self.scroll.y) / metrics.line_height_px()).floor() as usize;
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        if line >= document.line_count() {
            return None;
        }
        let position = self.position_at(point, window, cx);
        let visual = projection.as_ref().map_or(position, |projection| projection.visual(position));
        let past = point.x - self.x_of(visual, window, cx);
        (visual.column < document.line_len(line) || f32::from(past) < metrics.space_width / 2.).then(|| self.char_index(position))
    }

    /// The place in the window of a visual position's left (`visualPositionToXY`).
    fn x_of(&self, position: Position, window: &Window, cx: &App) -> Pixels {
        let (bounds, _) = self.painted.get();
        let metrics = self.metrics(cx);
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        let (font, size) = self.font(cx);
        let left = self.text_left(bounds, &self.gutter(cx)) - self.scroll.x;
        left + x_for_column(document, position.line, position.column, &metrics, font, size, window)
    }

    /// `showInfoTooltip`: shows the problem at `offset`, `keep`ing it as the mouse moves.
    pub(super) fn show_info_tooltip(&mut self, offset: usize, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_hover(cx);
        let Some(problem) = self.problem_at(offset) else { return };
        let (x, line) = self.problem_position(offset, problem.0.end, window, cx);
        let (bounds, _) = self.painted.get();
        let line_height = self.metrics(cx).line_height_px();
        let top = bounds.origin.y + line_height * line as f32 - self.scroll.y;
        let mut at = point(x.floor(), top + line_height);
        // `guessBestPopupLocation`: in the middle of a view that doesn't show the place.
        if !bounds.contains(&at) && !bounds.contains(&point(at.x, top)) {
            let left = self.text_left(bounds, &self.gutter(cx));
            at = point(left + (bounds.right() - left) / 3., bounds.origin.y + bounds.size.height / 2.);
        }
        let this = cx.weak_entity();
        let on_event = Rc::new(move |event, cx: &mut App| {
            let update = this.update(cx, |this, cx| match (event, &mut this.hover.current) {
                // `myKeepPopupOnMouseMove`.
                (PopupEvent::Pressed, Some(current)) => current.keep = true,
                (PopupEvent::Pressed, None) => {}
                (PopupEvent::LinkOpened, _) => this.close_hover(cx),
            });
            update.ok();
        });
        let popup = highlight_hover_popup::show(&problem.1, at, line_height, on_event, window, cx);
        self.hover.tracker.reset();
        // Any key (`MyActionListener`, `beforeEditorTyping`, Escape) and another window taking the focus.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, _, cx| drop(this.update(cx, |this, cx| this.close_hover(cx))));
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.close_hover(cx);
            }
        });
        let blur = cx.on_release(|this, cx| {
            if let Some(current) = this.hover.current.take() {
                current.popup.close(cx);
            }
        });
        self.hover.current = Some(Current { popup, problem, keep, scroll: self.scroll, _closing: vec![keys, activation, blur] });
        cx.notify();
    }

    /// `HoverPopupContext.getPopupPosition`: at the offset, on the problem's last line, or on the line
    /// before where the last one ends left of it; as a place in the window and a visual line.
    fn problem_position(&self, offset: usize, end: usize, window: &Window, cx: &App) -> (Pixels, usize) {
        let projection = self.projection(cx);
        let visual = |offset| {
            let position = self.position_of(offset);
            projection.as_ref().map_or(position, |projection| projection.visual(position))
        };
        let (target, end) = (visual(offset), visual(end.min(self.document.len_chars())));
        let x = self.x_of(target, window, cx);
        let line = match end.line {
            line if line <= target.line => target.line,
            line if self.x_of(end, window, cx) > x => line,
            line => line - 1,
        };
        (x, line)
    }

    /// `ShowErrorDescriptionAction`: the problem at the caret.
    pub(super) fn show_error_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_info_tooltip(self.caret_offset(), true, window, cx);
    }

    /// `closeHint`.
    pub(super) fn close_hover(&mut self, cx: &mut Context<Self>) {
        self.hover.pending = None;
        if let Some(current) = self.hover.current.take() {
            current.popup.close(cx);
        }
    }

    /// While a popup shows, a press anywhere in the window or a scroll of the view closes it.
    pub(super) fn hover_watch(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if self.hover.current.as_ref().is_some_and(|current| current.scroll != self.scroll) {
            self.close_hover(cx);
        }
        let this = cx.weak_entity();
        let shown = self.hover.current.is_some() || self.hover.pending.is_some();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if shown {
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            this.update(cx, |this, cx| this.close_hover(cx)).ok();
                        }
                    });
                }
            },
        )
        .absolute()
        .size_0()
    }
}
