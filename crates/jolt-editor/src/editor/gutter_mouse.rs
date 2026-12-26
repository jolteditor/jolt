// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (processMousePressed, processMouseDragged,
//   tweakSelectionIfNecessary)
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (isBreakPointsOnLineNumbers)

//! The mouse in the gutter: a press there leaves the caret alone, as breakpoints and icons are what is clicked, and a drag
//! selects lines.

use super::caret_state::CaretState;
use super::{Editor, Granularity};
use crate::Position;
use crate::gutter::GutterArea;
use gpui::{App, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, px};

/// `editor.drag.sensitivity`: how far the mouse goes before it drags from the gutter.
const DRAG_SENSITIVITY: f32 = 5.;

/// A press in the gutter.
#[derive(Clone, Copy, Debug)]
pub(super) struct GutterPress {
    pub(super) area: GutterArea,
    at: Point<Pixels>,
    /// The line pressed, until the caret goes there: `mySuppressedByBreakpointsLastPressPosition` at the first drag from a line
    /// number, `myDragOnGutterSelectionStartLine` at the first one over the icons from there.
    line: Option<Position>,
    /// `myMouseDragStarted`.
    pub(super) dragged: bool,
    /// `myDragSelectionStarted`.
    selects: bool,
    /// `myLastPressedOnGutterIcon`: a drag from there selects nothing.
    on_icon: bool,
}

/// `isBreakPointsOnLineNumbers`, with `showBreakpointsOverLineNumbers` as it is by default.
fn breakpoints_on_line_numbers(cx: &App) -> bool {
    !jolt_ui::ide_scale::is_presentation_mode(cx) && !crate::ViewMode::get(cx).distraction_free
}

impl Editor {
    /// The gutter's area under a point; none beside the gutter.
    pub(super) fn gutter_area(&self, point: Point<Pixels>, cx: &App) -> Option<GutterArea> {
        if self.embedded.is_some() {
            return None;
        }
        let bounds = self.painted.get();
        let gutter = self.gutter(cx);
        let x = if self.mirrored { bounds.right() - point.x } else { point.x - bounds.origin.x };
        (x >= px(0.) && x < px(gutter.width)).then(|| gutter.area_at(x.into()))
    }

    /// The row at a height, which may be past the last one.
    fn row_at(&self, y: Pixels, cx: &App) -> usize {
        ((y - self.painted.get().origin.y + self.scroll.y) / self.metrics(cx).line_height_px()).floor().max(0.) as usize
    }

    /// The line at a height, if there is one.
    pub(super) fn line_at(&self, y: Pixels, cx: &App) -> Option<usize> {
        let view = self.projection(cx);
        let rows = view.as_ref().map_or(&self.document, |view| &view.doc).line_count();
        (self.row_at(y, cx) < rows).then(|| self.line_start_at(y, cx).line)
    }

    /// The start of the line at a height, or the text's end below it.
    pub(super) fn line_start_at(&self, y: Pixels, cx: &App) -> Position {
        let row = self.row_at(y, cx);
        let view = self.projection(cx);
        let doc = view.as_ref().map_or(&self.document, |view| &view.doc);
        if row >= doc.line_count() {
            return self.position_of(self.document.len_chars());
        }
        let row = view.as_ref().map_or(row, |view| view.text_row(row));
        let start = Position { line: row, column: 0 };
        view.map_or(start, |view| view.logical(start))
    }

    /// Where a row starts and ends.
    fn row_ends(&self, row: usize, cx: &App) -> (Position, Position) {
        let view = self.projection(cx);
        let doc = view.as_ref().map_or(&self.document, |view| &view.doc);
        let line = row.min(doc.line_count() - 1);
        let end = Position { line, column: doc.line_len(line) };
        let logical = |at| view.as_ref().map_or(at, |view| view.logical(at));
        (logical(Position { line, column: 0 }), logical(end))
    }

    /// `tweakSelectionIfNecessary`: Shift and a click on a line number select up to that line, or less.
    fn extend_to_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let own = self.own_caret();
        let (start, end) = own.selection();
        let row_of = |this: &Self, at: Position| this.projection(cx).map_or(at, |view| view.visual(at)).line;
        let first = row_of(self, start);
        let last = row_of(self, self.position_of(self.char_index(end) - 1));
        let state = if row < first {
            (end, self.row_ends(row, cx).0).into()
        } else if row > last {
            (start, self.row_ends(row, cx).1).into()
        } else if first == last {
            CaretState::at(own.caret)
        } else if own.lead == end {
            (end, self.row_ends(row + usize::from(row == first), cx).0).into()
        } else {
            (start, self.row_ends(row - usize::from(row == last), cx).1).into()
        };
        self.without_scrolling(|this| this.move_to(state, cx));
    }

    /// The gutter's part of `processMousePressed`. Whether there is nothing more to do; if not, the press is as one at the start
    /// of the line's text.
    pub(super) fn press_gutter(&mut self, area: GutterArea, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        self.gutter_press = None;
        if area == GutterArea::Annotations && self.close_pressed_annotation(event.button, event.modifiers, cx) {
            return true;
        }
        let numbers = area == GutterArea::LineNumbers;
        if numbers && event.button == MouseButton::Left && event.modifiers.shift && self.selection().is_some() {
            self.extend_to_row(self.row_at(event.position.y, cx), cx);
            return true;
        }
        let place = self.line_start_at(event.position.y, cx);
        let moves = numbers && !breakpoints_on_line_numbers(cx) || area == GutterArea::Folding { beside_text: true };
        let marks = matches!(area, GutterArea::LineMarkers | GutterArea::Folding { beside_text: false });
        let line = (!moves && (numbers || marks)).then_some(place);
        let on_icon = self.bookmark_under(event.position, cx).is_some();
        self.gutter_press = Some(GutterPress { area, at: event.position, line, dragged: false, selects: false, on_icon });
        self.drag = Some(Granularity::Character);
        if moves && numbers && event.click_count == 1 {
            self.secondary.clear();
            self.without_scrolling(|this| this.set_caret(place, false, cx));
            self.select_line_at_caret(cx);
            return true;
        }
        // The drag is only seen once the editor is painted.
        cx.notify();
        !moves
    }

    /// `selectLineAtCaret`, with the caret at the start of the next line, and dragging by lines from here on.
    fn select_line_at_caret(&mut self, cx: &mut Context<Self>) {
        let line = self.line_range(self.caret.line);
        self.drag = Some(Granularity::Line(self.caret.line));
        self.without_scrolling(|this| this.move_to(line.into(), cx));
        self.clicked_selection = Some((line, std::time::Instant::now()));
    }

    /// The gutter's part of `processMouseDragged`. Whether the drag goes on to select up to the mouse.
    pub(super) fn drag_from_gutter(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut press) = self.gutter_press else { return true };
        let numbers = press.area == GutterArea::LineNumbers;
        if !press.dragged {
            let by = event.position - press.at;
            if by.x.abs() < px(DRAG_SENSITIVITY) && by.y.abs() < px(DRAG_SENSITIVITY) {
                return false;
            }
            press.dragged = true;
            if numbers && let Some(place) = press.line.take() {
                self.secondary.clear();
                self.without_scrolling(|this| this.set_caret(place, false, cx));
            }
        }
        let over = self.gutter_area(event.position, cx);
        if over != Some(GutterArea::Annotations) {
            if matches!(over, Some(GutterArea::LineMarkers | GutterArea::Folding { beside_text: false }))
                && let Some(place) = press.line.take()
            {
                self.without_scrolling(|this| this.set_caret(place, false, cx));
            }
            let by_lines = matches!(self.drag, Some(Granularity::Line(_)));
            if over == Some(GutterArea::LineNumbers) && breakpoints_on_line_numbers(cx) && !by_lines && !press.selects && !press.on_icon {
                self.select_line_at_caret(cx);
                if !numbers {
                    self.drag = Some(Granularity::Character);
                }
            }
            press.selects = true;
        }
        self.gutter_press = Some(press);
        over != Some(GutterArea::Annotations) && !press.on_icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use gpui::{Bounds, Modifiers, point, size};

    /// Presses at a point, drags over the others, and gives the offsets of the end that stays, the caret and the selection.
    fn dragged(points: &[(f32, usize)], clicks: usize, cx: &mut gpui::TestAppContext) -> [usize; 4] {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let document = Document::from_text("one two three\nfour five six\nseven eight\nnine ten\neleven\n");
        let window = cx.add_window(|window, cx| Editor::new(std::sync::Arc::new(document), window, cx));
        let done = window.update(cx, |editor, window, cx| {
            let row = editor.metrics(cx).line_height_px();
            editor.painted.set(Bounds::new(Point::default(), size(px(800.), row * 20.)));
            editor.select_range(0, 0, cx);
            let at = |(x, line): (f32, usize)| point(px(x), row * (line as f32 + 0.5));
            let (button, modifiers) = (MouseButton::Left, Modifiers::default());
            for click_count in 1..=clicks {
                let event = MouseDownEvent { button, position: at(points[0]), modifiers, click_count, first_mouse: false };
                editor.mouse_pressed(&event, window, cx);
            }
            for place in &points[1..] {
                editor.on_mouse_drag(&MouseMoveEvent { position: at(*place), pressed_button: Some(button), modifiers }, window, cx);
            }
            editor.end_drag();
            editor.perform_all(&[], window, cx)[0]
        });
        done.unwrap()
    }

    #[gpui::test]
    fn a_press_in_the_gutter_leaves_the_caret_and_a_drag_selects_lines(cx: &mut gpui::TestAppContext) {
        let (numbers, icons, text) = (15., 40., 100.);
        let mut dragged = |points: &[(f32, usize)], clicks| dragged(points, clicks, cx);
        for x in [numbers, icons] {
            assert_eq!(dragged(&[(x, 1)], 1), [0, 0, 0, 0]);
            assert_eq!(dragged(&[(x, 1)], 3), [0, 0, 0, 0]);
            // Not far enough for a drag.
            assert_eq!(dragged(&[(x, 1), (x + 3., 1)], 1), [0, 0, 0, 0]);
        }
        // Whole lines from the numbers, up to the start of the line from the icons.
        assert_eq!(dragged(&[(numbers, 1), (numbers, 2), (numbers, 3)], 1), [14, 49, 14, 49]);
        assert_eq!(dragged(&[(numbers, 3), (numbers, 2), (numbers, 1)], 1), [49, 14, 14, 49]);
        assert_eq!(dragged(&[(icons, 1), (icons, 2), (icons, 3)], 1), [14, 40, 14, 40]);
        // At once to the text, no line is taken as a whole.
        assert_eq!(dragged(&[(numbers, 1), (text, 3)], 1), [14, 40, 14, 40]);
    }
}
