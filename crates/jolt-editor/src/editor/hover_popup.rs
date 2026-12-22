// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/EditorMouseHoverPopupManager.java
// - platform/lang-impl/src/com/intellij/openapi/editor/HoverPopupContext.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (createEditorMouseEvent)
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (getVisibleBestPopupLocation)

//! A popup with the message of the problem under the mouse, or at the caret, and the documentation of
//! what is there.

use std::ops::Range;
use std::time::Duration;

use jolt_ui::documentation_pane::Documentation;
use jolt_ui::highlight_hover_popup::{self, Contents, MouseMovementTracker, PopupEvent, ShownPopup};

use super::*;

/// `EditorSettingsExternalizable.TOOLTIPS_DELAY_RANGE`'s initial value.
const TOOLTIPS_DELAY: Duration = Duration::from_millis(500);
/// How long the mouse rests before the documentation is asked for, within that delay.
const REQUEST_DELAY: Duration = Duration::from_millis(100);
/// How long a problem's message then waits for the documentation (`DEFAULT_UI_RESPONSE_TIMEOUT`).
const DOCUMENTATION_WAIT: Duration = Duration::from_millis(300);

/// The documentation of the text in `range`.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverDocumentation {
    pub range: Range<usize>,
    pub documentation: Documentation,
}

/// Finds the documentation of what is at an offset, if there is anyone to ask.
pub type DocumentationProvider = Rc<dyn Fn(usize, &mut App) -> Option<gpui::Task<Option<HoverDocumentation>>>>;

/// The popup shown and the one to come.
#[derive(Default)]
pub(super) struct HoverPopups {
    current: Option<Current>,
    /// The popup shows after a while on the problem (`myAlarm`).
    pending: Option<Pending>,
    provider: Option<DocumentationProvider>,
    tracker: MouseMovementTracker,
    /// The mouse has just come into the editor, perhaps as a popup over it closed (`mySkipNextMovement`).
    skip_next_movement: bool,
}

struct Pending {
    /// The text it is for.
    element: Range<usize>,
    _task: gpui::Task<()>,
    /// Any key stops it.
    _keys: gpui::Subscription,
}

type Problem = (Range<usize>, SharedString);

/// `HoverPopupContext` with its popup.
struct Current {
    popup: ShownPopup,
    problem: Option<Problem>,
    /// The text it is for.
    element: Range<usize>,
    /// Moving the mouse leaves it (`keepPopupOnMouseMove`).
    keep: bool,
    /// Where the view was: scrolling closes it (`MyVisibleAreaListener`).
    scroll: Point<Pixels>,
    _closing: Vec<gpui::Subscription>,
}

impl Editor {
    /// `handleMouseMoved`.
    pub(super) fn on_hover_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.hover.skip_next_movement) || self.hover.current.as_ref().is_some_and(|current| current.keep) {
            self.hover.pending = None;
            return;
        }
        // `getCurrentHintBounds`, with a tolerance around it.
        let tolerance = px((self.metrics(cx).line_height / 3) as f32);
        let target = self.hover.current.as_ref().map(|current| current.popup.bounds.dilate(tolerance));
        if self.hover.tracker.is_moving_towards(window.bounds().origin + event.position, target) {
            self.hover.pending = None;
            return;
        }
        // `isPopupDisabled`: another app, or a popup, has the focus.
        let offset = Some(event)
            .filter(|event| window.is_window_active() && event.pressed_button.is_none() && !event.modifiers.modified())
            .and_then(|event| self.offset_under(event.position, window, cx));
        let Some(offset) = offset else { return self.close_hover(cx) };
        let (problem, element) = (self.problem_at(offset), self.hovered_word(offset));
        let provider = self.hover.provider.clone().filter(|_| element.is_some());
        if problem.is_none() && provider.is_none() {
            return self.close_hover(cx);
        }
        let element = element.unwrap_or(offset..offset);
        if let Some(current) = &self.hover.current {
            if current.problem == problem && (current.element.start..=current.element.end).contains(&offset) {
                self.hover.pending = None;
                return;
            }
            // Another place in the same problem changes the popup, and another problem closes it
            // (`HoverPopupContext.Relation`).
            if problem.is_none() || current.problem != problem {
                self.close_popup(cx);
            }
        }
        if self.hover.pending.as_ref().is_some_and(|pending| pending.element == element && !element.is_empty() && provider.is_some()) {
            // IntelliJ waits from the last movement on; moving within a word needs no new request.
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            executor.timer(REQUEST_DELAY).await;
            let asked = cx.update(|_, cx| provider.and_then(|provider| provider(offset, cx))).ok().flatten();
            executor.timer(TOOLTIPS_DELAY - REQUEST_DELAY).await;
            let show = |documentation, cx: &mut gpui::AsyncWindowContext| {
                this.update_in(cx, |this, window, cx| this.show_hover(offset, documentation, false, window, cx)).ok();
            };
            let Some(asked) = asked else { return show(None, cx) };
            if problem.is_none() {
                return show(asked.await, cx);
            }
            match gpui::FutureExt::with_timeout(asked, DOCUMENTATION_WAIT, &executor).await {
                Ok(documentation) => show(documentation, cx),
                Err(_) => show(None, cx),
            }
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, _, cx| drop(this.update(cx, |this, _| this.hover.pending = None)));
        self.hover.pending = Some(Pending { element, _task: task, _keys: keys });
    }

    /// Asks `provider` for the documentation of what the mouse is over.
    pub fn set_documentation_provider(&mut self, provider: Option<DocumentationProvider>) {
        self.hover.provider = provider;
    }

    /// The word at `offset`, or the character that isn't a space.
    fn hovered_word(&self, offset: usize) -> Option<Range<usize>> {
        let position = self.position_of(offset);
        let line: Vec<char> = self.document.line(position.line).chars().collect();
        let is_word = |index: usize| line.get(index).is_some_and(|c| c.is_alphanumeric() || *c == '_');
        let column = position.column;
        let (mut start, mut end) = (column, column);
        while start > 0 && is_word(start - 1) {
            start -= 1;
        }
        while is_word(end) {
            end += 1;
        }
        if start == end {
            let shown = |index: usize| line.get(index).is_some_and(|c| !c.is_whitespace());
            start = if shown(column) { column } else { column.checked_sub(1).filter(|before| shown(*before))? };
            end = start + 1;
        }
        Some(offset - column + start..offset - column + end)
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

    /// `showInfoTooltip`: shows the problem at `offset` and the documentation, `keep`ing them as the
    /// mouse moves.
    fn show_hover(
        &mut self,
        offset: usize,
        documentation: Option<HoverDocumentation>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popup(cx);
        let problem = self.problem_at(offset);
        if problem.is_none() && documentation.is_none() {
            return;
        }
        let found = documentation.as_ref().map(|found| found.range.clone()).filter(|range| !range.is_empty());
        let element = found.or_else(|| self.hovered_word(offset)).unwrap_or(offset..offset);
        // `HoverPopupContext.getPopupPosition`: without a problem, at the element's start on the line.
        let (target, end) = match &problem {
            Some(problem) => (offset, problem.0.end),
            None if self.position_of(element.start).line == self.position_of(offset).line => (element.start, element.start),
            None => (offset, offset),
        };
        let (x, line) = self.problem_position(target, end, window, cx);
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
        let contents = Contents {
            message: problem.as_ref().map(|problem| problem.1.as_ref()),
            documentation: documentation
                .as_ref()
                .map(|found| (&found.documentation, highlighting::code_spans as highlight_hover_popup::Highlight)),
        };
        let popup = highlight_hover_popup::show(&contents, at, line_height, on_event, window, cx);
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
        self.hover.current = Some(Current { popup, problem, element, keep, scroll: self.scroll, _closing: vec![keys, activation, blur] });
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
        self.hover.pending = None;
        self.show_hover(self.caret_offset(), None, true, window, cx);
    }

    /// `closeHint`.
    pub(super) fn close_hover(&mut self, cx: &mut Context<Self>) {
        self.hover.pending = None;
        self.close_popup(cx);
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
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
