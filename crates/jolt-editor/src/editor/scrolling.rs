// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/ScrollPositionCalculatorImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/ScrollingModelImpl.java (stickyPanelAdjust)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (processMouseDragged, ScrollingTimer)
// - platform/ide-core-impl/src/com/intellij/openapi/editor/ex/EditorSettingsExternalizable.java (the scroll offsets)

//! Scrolling to the caret, and while a selection is dragged past the text's edge.

use super::*;
use crate::settings::ScrollSettings;

/// `editor.scrolling.animation.interval.ms`.
const DRAG_SCROLL_INTERVAL: Duration = Duration::from_millis(100);
/// `ScrollingTimer.CYCLE_SIZE`.
const CYCLE_SIZE: i32 = 20;

/// `getVerticalOffset`, a view's top for a line whose top is `y`.
#[derive(Clone, Copy)]
struct Vertical {
    y: i32,
    line_height: i32,
    /// The top of the first line to keep visible with it, and the bottom of the last.
    bounds: (i32, i32),
    height: i32,
    settings: ScrollSettings,
}

impl Vertical {
    /// `ScrollType.CENTER`: a third of the way down the view, or centered when the view is too
    /// short for that.
    fn center(self) -> i32 {
        let one_third = self.y - self.height / 3;
        if one_third < self.bounds.0 { one_third } else { self.y - (self.height - self.line_height).max(0) / 2 }
    }

    /// `calcOffsetsToScroll`: with `isRefrainFromScrolling`, what is in view isn't scrolled to the center.
    fn stays(self, top: i32) -> bool {
        self.settings.refrain && (top..top + self.height).contains(&self.y)
    }

    /// `ScrollType.RELATIVE`: just far enough, or by the scroll jump where the caret stays in view.
    fn relative(self, top: i32) -> i32 {
        let (first, last) = self.bounds;
        if last - first > self.height {
            self.center()
        } else if top + self.height < last {
            let bottom = top + self.height;
            // `addVerticalOffsetToPosition`: whole lines from the view's edge.
            let jumped = match self.settings.vertical_jump as i32 {
                0 => bottom,
                jump => (bottom / self.line_height + jump) * self.line_height,
            };
            last.max(jumped.min(first + self.height)) - self.height
        } else if top > first {
            let jumped = match self.settings.vertical_jump as i32 {
                0 => top,
                jump => (top / self.line_height - jump).max(0) * self.line_height,
            };
            first.min(jumped.max(last - self.height))
        } else {
            top
        }
    }

    /// `ScrollType.MAKE_VISIBLE`.
    fn visible(self, top: i32) -> i32 {
        match self.stays(top) {
            true => self.relative(top),
            false if self.is_hidden(top) => self.center(),
            false => top,
        }
    }

    /// Whether the caret's line, or what is to show around it, is out of a view at `top`.
    fn is_hidden(self, top: i32) -> bool {
        top > self.bounds.0 || top + self.height < self.bounds.1
    }

    /// `ScrollType.CENTER_DOWN`, or `CENTER_UP`: centered unless it is in view past the center.
    fn toward(self, top: i32, down: bool) -> i32 {
        if self.stays(top) {
            return self.relative(top);
        }
        let center = self.center();
        if self.is_hidden(top) || if down { top < center } else { top > center } { center } else { top }
    }
}

/// `getHorizontalOffset`: a view's left, for the caret at `x`; the text's start when a scroll that is to show it `from_start`
/// can.
fn horizontal_offset(x: i32, left: i32, width: i32, space: i32, from_start: bool, settings: ScrollSettings) -> i32 {
    let margin = settings.horizontal_offset as i32 * space;
    let jump = settings.horizontal_jump as i32 * space;
    if 2 * margin > width {
        x - width / 2
    } else if x + margin > left + width {
        (x + margin).max((x + width - margin).min(left + width + jump)) - width
    } else if x - margin < left && from_start && x + margin < width {
        0
    } else if x - margin < left {
        (x - margin).min((x - width + margin).max(left - jump))
    } else {
        left
    }
}

/// `ScrollingTimer` for one direction: how many ticks a step takes, and how far it goes.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Steps {
    cycles: i32,
    step: i32,
    passed: i32,
}

impl Steps {
    /// Steps for the mouse `distance` past the edge: more often, then farther.
    fn set(&mut self, distance: i32) {
        self.step = if distance == 0 { 0 } else { distance.signum() + distance / CYCLE_SIZE };
        if distance != 0 {
            self.cycles = CYCLE_SIZE / distance.abs() + 1;
        }
    }

    fn tick(&mut self) -> i32 {
        self.passed += 1;
        if self.passed < self.cycles {
            return 0;
        }
        self.passed = 0;
        self.step
    }
}

/// A selection dragged past the text's edge.
#[derive(Default)]
pub(super) struct DragScroll {
    across: Steps,
    down: Steps,
    timer: Option<gpui::Task<()>>,
}

impl Editor {
    fn vertical(&self, position: Position, cx: &App) -> Vertical {
        let line_height = self.metrics(cx).line_height;
        let projection = self.projection(cx);
        let settings = cx.try_global::<crate::GeneralSettings>().map(|settings| settings.scrolling).unwrap_or_default();
        let around = settings.vertical_offset as usize;
        let visual = |p: Position| projection.as_ref().map_or(p, |view| view.visual(p)).line;
        let line = if position == self.caret { self.shown_caret(projection.as_deref()).line } else { visual(position) };
        // `stickyPanelAdjust`: the view ends where the sticky lines do, and what is to show is as much higher.
        let covered = self.sticky_lines_height(cx);
        let y = line as i32 * line_height - covered;
        // `addVerticalOffsetToPosition`: from the row that is there then, and the whole line's ends when it is wrapped.
        let line = (y.max(0) / line_height) as usize;
        let (first, last) = match projection.as_ref().filter(|_| self.soft_wraps()) {
            Some(view) => {
                let whole = view.logical(Position { line: view.text_row(line), column: 0 }).line;
                let above = visual(Position { line: whole, column: 0 }).saturating_sub(around);
                let above = view.logical(Position { line: above, column: 0 });
                let end = Position { line: whole, column: self.document.line_len(whole) };
                (visual(Position { column: 0, ..above }), visual(end) + around)
            }
            None => (line.saturating_sub(around), line + around),
        };
        let bounds = match around {
            0 => (y, y + line_height),
            _ => (first as i32 * line_height, (last as i32 + 1) * line_height),
        };
        let height = f32::from(self.painted.get().size.height) as i32 - covered;
        Vertical { y, line_height, bounds, height, settings }
    }

    /// `scrollToCaret(ScrollType.RELATIVE)`: scrolls just enough to show the caret and what is
    /// around it. Sideways it does so with the next frame, which can measure the line.
    pub(super) fn scroll_to_caret(&mut self, cx: &App) {
        self.begin_scroll();
        self.reveal_column = true;
        if self.painted.get().size.height > px(0.) {
            self.scroll.y = px(self.vertical(self.caret, cx).relative(f32::from(self.scroll.y) as i32) as f32);
        }
        self.clamp_scroll(cx);
    }

    /// `scrollTo(ScrollType.RELATIVE)` with the start of a line.
    pub(super) fn scroll_to_line_start(&mut self, line: usize, cx: &App) {
        self.begin_scroll();
        let vertical = self.vertical(Position { line, column: 0 }, cx);
        self.scroll = point(px(0.), px(vertical.relative(f32::from(self.scroll.y) as i32) as f32));
        self.clamp_scroll(cx);
    }

    /// `scrollToCaret(ScrollType.MAKE_VISIBLE)`: to the center unless the caret is in view.
    pub fn make_caret_visible(&mut self, cx: &mut Context<Self>) {
        self.begin_scroll();
        (self.reveal_column, self.reveal_from_start) = (true, true);
        if self.painted.get().size.height > px(0.) {
            self.scroll.y = px(self.vertical(self.caret, cx).visible(f32::from(self.scroll.y) as i32) as f32);
        }
        self.clamp_scroll(cx);
        cx.notify();
    }

    /// Whether the top left of the character at `offset` is in view.
    pub(super) fn is_in_view(&self, offset: usize, cx: &App) -> bool {
        let (x, y) = self.hint_place(offset, cx);
        let (x, y) = (px(x) - self.scroll.x, px(y) - self.scroll.y);
        let size = self.painted.get().size;
        x >= px(0.) && y >= px(0.) && x < size.width - px(self.gutter(cx).width) && y < size.height
    }

    /// `ScrollType.CENTER`.
    pub(super) fn scroll_to_center(&mut self, position: Position, cx: &App) {
        self.begin_scroll();
        self.reveal_column |= position == self.caret;
        let (vertical, top) = (self.vertical(position, cx), f32::from(self.scroll.y) as i32);
        self.scroll.y = px(if vertical.stays(top) { vertical.relative(top) } else { vertical.center() } as f32);
        self.clamp_scroll(cx);
    }

    /// `ScrollType.CENTER` in a view without a height.
    pub(super) fn scroll_caret_to_top(&mut self, cx: &App) {
        self.scroll.y = px(self.vertical(self.caret, cx).y as f32);
        self.clamp_scroll(cx);
    }

    /// `ScrollToCenterAction`: also with "minimize editor scrolling", which keeps a visible caret where it is.
    pub(super) fn center_caret(&mut self, cx: &App) {
        self.begin_scroll();
        self.reveal_column = true;
        self.scroll.y = px(self.vertical(self.caret, cx).center() as f32);
    }

    /// `ScrollType.CENTER_DOWN`, or `CENTER_UP`.
    pub(super) fn scroll_toward(&mut self, position: Position, down: bool, cx: &App) {
        self.begin_scroll();
        self.reveal_column |= position == self.caret;
        self.scroll.y = px(self.vertical(position, cx).toward(f32::from(self.scroll.y) as i32, down) as f32);
        self.clamp_scroll(cx);
    }

    /// The whole lines in view up or down (`moveCaretPageUp`, `moveCaretPageDown`), before the
    /// caret moves.
    pub(super) fn scroll_page(&mut self, down: bool, cx: &App) {
        self.begin_scroll();
        let line = self.metrics(cx).line_height_px();
        let page = line * (self.painted.get().size.height / line).floor();
        let y = self.scroll.y + if down { page } else { -page };
        // `adjustYToVisualLineBase`.
        self.scroll.y = line * (y / line).floor();
        self.clamp_scroll(cx);
    }

    /// Scrolls sideways to the caret, if it was scrolled to since the last frame.
    pub(super) fn reveal_caret_column(&mut self, window: &Window, cx: &App) {
        let bounds = self.painted.get();
        let gutter = self.gutter(cx);
        let width = bounds.size.width - self.beside_text(&gutter, cx);
        if !self.reveal_column || width <= px(0.) {
            return;
        }
        self.reveal_column = false;
        let from_start = std::mem::take(&mut self.reveal_from_start);
        // Wrapped rows fit: only a caret past their ends can be out of view.
        if self.soft_wraps() && self.far_caret.get() == px(0.) {
            return;
        }
        let projection = self.projection(cx);
        let caret = self.shown_caret(projection.as_deref());
        let end = projection.as_ref().map_or(&self.document, |view| &view.doc).line_len(caret.line);
        let start = self.text_left(bounds, &gutter, cx) - self.scroll.x;
        let in_tab = px(self.in_tab() as f32 * self.metrics(cx).space_width);
        let x = |column| self.x_of(Position { column, ..caret }, window, cx) - start;
        // The line may be wider than it is taken for (`EditorSizeManager` never takes the caret's for its columns).
        self.note_line_width(caret.line, x(end), cx);
        let space = crate::gutter::string_width(self.metrics(cx).space_width) as i32;
        let left = f32::from(self.scroll.x);
        let settings = cx.try_global::<crate::GeneralSettings>().map(|settings| settings.scrolling).unwrap_or_default();
        let offset = horizontal_offset(
            f32::from(x(caret.column) + in_tab) as i32,
            left as i32,
            f32::from(width) as i32,
            space,
            from_start,
            settings,
        );
        if offset != left as i32 {
            self.scroll.x = px(offset as f32);
            self.clamp_scroll(cx);
        }
    }

    /// Moves the caret as the mouse does, which doesn't scroll to it.
    pub(super) fn without_scrolling(&mut self, moved: impl FnOnce(&mut Self)) {
        let before = (self.scroll, self.reveal_column);
        moved(self);
        (self.scroll, self.reveal_column) = before;
    }

    /// `processMouseDragged`: selects up to the mouse, or while it is past an edge that the view can
    /// scroll over, scrolls that way.
    pub(super) fn on_mouse_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        if event.pressed_button != Some(self.press.as_ref().map_or(MouseButton::Left, |press| press.button())) {
            self.end_drag();
            return;
        }
        if !self.drag_from_gutter(event, cx) {
            return;
        }
        self.caret_animation.borrow_mut().motion.is_dragged = true;
        let bounds = self.painted.get();
        let gutter = self.gutter(cx);
        let left = self.text_left(bounds, &gutter, cx);
        let right = left + bounds.size.width - self.beside_text(&gutter, cx);
        let mouse = event.position;
        let across = if mouse.x < left && self.scroll.x > px(0.) { mouse.x - left } else { (mouse.x - right).max(px(0.)) };
        let down = if mouse.y < bounds.top() && self.scroll.y > px(0.) {
            mouse.y - bounds.top()
        } else if self.scroll.y < self.max_scroll_y(cx) {
            (mouse.y - bounds.bottom()).max(px(0.))
        } else {
            px(0.)
        };
        let (across, down) = (f32::from(across) as i32, f32::from(down) as i32);
        if across == 0 && down == 0 {
            self.drag_scroll.timer = None;
            if self.drag_carets(event, window, cx) {
                return;
            }
            let spot = self.place_under(self.dragged_to(mouse, cx), window, cx);
            let position = spot.place;
            self.without_scrolling(|this| this.select_to(position, cx));
            if self.caret == position {
                self.set_in_tab(spot.in_tab);
            }
            let end = self.wrapped_end_at(self.dragged_to(mouse, cx), cx).filter(|_| self.caret == position);
            self.beside_wrap = end.map(|end| (position, end));
            return;
        }
        self.drag_scroll.across.set(across);
        self.drag_scroll.down.set(down);
        if self.drag_scroll.timer.is_none() {
            self.drag_scroll.timer = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(DRAG_SCROLL_INTERVAL).await;
                    if this.update(cx, |this, cx| this.drag_tick(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn drag_tick(&mut self, cx: &mut Context<Self>) {
        let (across, down) = (self.drag_scroll.across.tick(), self.drag_scroll.down.tick());
        if self.drag_carets_tick(across, down, cx) {
            return;
        }
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |view| &view.doc);
        let caret = self.shown_caret(projection.as_deref());
        let moved = |from: usize, by: i32| from.saturating_add_signed(by as isize);
        let line = moved(caret.line, down).min(document.line_count().saturating_sub(1));
        let line = match projection.as_ref().and_then(|view| view.empty_rows(line)) {
            Some(rows) if down < 0 || rows.end == document.line_count() => rows.start.saturating_sub(1),
            Some(rows) => rows.end,
            None => line,
        };
        let column = moved(caret.column, across);
        let column = if self.has_virtual_space(cx) { column } else { column.min(document.line_len(line)) };
        let position = Position { line, column };
        let position = projection.as_ref().map_or(position, |view| view.logical(position));
        self.scroll_at_once();
        self.select_to(position, cx);
    }

    pub(super) fn end_drag(&mut self) -> bool {
        self.drag_scroll.timer = None;
        self.gutter_press = None;
        self.caret_animation.borrow_mut().motion.is_dragged = false;
        self.drag.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_just_enough_down_and_up() {
        // Ten lines of 20 in view, with one line kept around the caret's.
        let line = |line: i32| Vertical {
            y: line * 20,
            line_height: 20,
            bounds: ((line - 1).max(0) * 20, (line + 2) * 20),
            height: 200,
            settings: Default::default(),
        };
        assert_eq!(line(8).relative(0), 0);
        assert_eq!(line(9).relative(0), 20);
        assert_eq!(line(5).relative(100), 80);
        assert_eq!(line(0).relative(100), 0);
        assert_eq!(line(30).center(), 600 - 66);
        // Too short for three lines: the line is centered.
        assert_eq!(Vertical { height: 40, ..line(5) }.relative(0), 100 - 10);
    }

    #[test]
    fn scrolls_toward_the_center_only_when_hidden_or_before_it() {
        let line = Vertical { y: 600, line_height: 20, bounds: (580, 640), height: 200, settings: Default::default() };
        assert_eq!(line.toward(0, true), 534);
        assert_eq!(line.toward(560, true), 560);
        assert_eq!(line.toward(560, false), 534);
        assert_eq!([0, 500, 700].map(|top| line.visible(top)), [534, 500, 534]);
        // What is in view stays there with "minimize editor scrolling".
        let line = Vertical { settings: ScrollSettings { refrain: true, ..Default::default() }, ..line };
        assert_eq!(line.toward(560, false), 560);
        assert_eq!(line.toward(590, true), 580);
        assert_eq!(line.toward(0, true), 534);
    }

    #[test]
    fn scroll_jumps_go_farther_but_keep_the_caret_in_view() {
        let settings = ScrollSettings { vertical_jump: 4, horizontal_jump: 5, ..Default::default() };
        let line =
            |line: i32| Vertical { y: line * 20, line_height: 20, bounds: ((line - 1) * 20, (line + 2) * 20), height: 200, settings };
        assert_eq!(line(9).relative(0), 80);
        assert_eq!(line(5).relative(100), 20);
        // The line above the caret's stays in view.
        assert_eq!(line(9).relative(200), 120);
        let far = |line: Vertical| Vertical { settings: ScrollSettings { vertical_jump: 50, ..settings }, ..line };
        assert_eq!(far(line(9)).relative(0), 160);
        assert_eq!(far(line(9)).relative(200), 20);
        assert_eq!(horizontal_offset(377, 0, 400, 8, false, settings), 40);
        assert_eq!(horizontal_offset(100, 80, 400, 8, false, settings), 40);
    }

    #[test]
    fn scrolls_sideways_with_three_columns_around_the_caret() {
        assert_eq!(horizontal_offset(100, 0, 400, 8, false, Default::default()), 0);
        assert_eq!(horizontal_offset(376, 0, 400, 8, false, Default::default()), 0);
        assert_eq!(horizontal_offset(377, 0, 400, 8, false, Default::default()), 1);
        assert_eq!(horizontal_offset(100, 200, 400, 8, false, Default::default()), 76);
        assert_eq!(horizontal_offset(100, 0, 40, 8, false, Default::default()), 80);
        // One that is to show the text's start does if the caret shows there.
        assert_eq!(horizontal_offset(100, 200, 400, 8, true, Default::default()), 0);
        assert_eq!(horizontal_offset(500, 600, 400, 8, true, Default::default()), 476);
    }

    #[test]
    fn a_drag_scrolls_faster_farther_from_the_edge() {
        let mut steps = Steps::default();
        steps.set(5);
        assert_eq!((steps.cycles, steps.step), (5, 1));
        assert_eq!((0..5).map(|_| steps.tick()).collect::<Vec<_>>(), [0, 0, 0, 0, 1]);
        steps.set(-45);
        assert_eq!((steps.cycles, steps.step), (1, -3));
        steps.set(0);
        assert_eq!(steps.step, 0);
    }

    /// `LatchingScroll`: a slanted swipe scrolls the way it goes further.
    #[gpui::test]
    fn a_slanted_swipe_does_not_drift(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let text = format!("{}\n", "word ".repeat(2000)).repeat(500);
        let window = cx.add_window(|window, cx| Editor::new(std::sync::Arc::new(crate::Document::from_text(&text)), window, cx));
        gpui::AppContext::update_window(cx, window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        let mut swipe = |x: f32, y: f32| {
            cx.advance_clock(std::time::Duration::from_millis(if y == 0. { 201 } else { 8 }));
            window
                .update(cx, |editor, window, cx| {
                    let delta = gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y)));
                    editor.scroll_by_wheel(&gpui::ScrollEvent { delta, ..Default::default() }, window, cx);
                    (f32::from(editor.scroll.x), f32::from(editor.scroll.y))
                })
                .unwrap()
        };
        assert_eq!(swipe(-10., -30.), (0., 30.));
        assert_eq!(swipe(-10., -30.), (0., 60.));
        assert_eq!(swipe(-30., 0.), (30., 60.));
    }
}
