// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java
// - platform/platform-api/src/com/intellij/openapi/editor/EditorModificationUtil.java

//! Several carets and their selections by mouse: the keymap's mouse shortcuts that add a caret, or select a rectangle.

use jolt_ui::popup_menu::ActionClicks;

use super::*;
use crate::line_actions::{advance, visual_column};

/// A place that may be past a line's end or in a tab: its line and column with tabs expanded (`LogicalPosition`).
type Place = (usize, usize);

/// The press that a drag started with.
pub(super) struct Press {
    button: MouseButton,
    /// Whether it was in the gutter: what is dragged from there starts and ends at lines' starts.
    in_gutter: bool,
    /// `myLastMousePressedLocation`.
    from: Place,
    /// `myCaretStateBeforeLastPress`: the carets that the dragged ones are added to.
    before: Vec<CaretState>,
    /// `myLastPressCreatedCaret`.
    created: bool,
    /// `myCurrentDragIsSubstantial`.
    dragged: bool,
    /// While several carets are dragged, up to where, and whether they select a rectangle.
    target: Option<(Place, bool)>,
}

impl Press {
    pub(super) fn button(&self) -> MouseButton {
        self.button
    }
}

/// What a mouse button does with these keys down, however often it was clicked (`createMouseShortcut`).
#[derive(Clone, Copy, Default)]
struct Gesture {
    /// `isColumnSelectionDragEvent`.
    rectangle: bool,
    /// `isAddRectangularSelectionEvent`.
    add_rectangle: bool,
    /// `isToggleCaretEvent`.
    toggle: bool,
    /// `isCreateRectangularSelectionEvent`.
    rectangle_to: bool,
}

impl Gesture {
    fn of(modifiers: gpui::Modifiers, button: MouseButton, cx: &App) -> Self {
        let ids = ActionClicks::actions(modifiers, button, 1, cx);
        let has = |id: &str| ids.iter().any(|known| known == id);
        let add_rectangle = has("EditorAddRectangularSelectionOnMouseDrag");
        Self {
            rectangle: has("EditorCreateRectangularSelectionOnMouseDrag"),
            add_rectangle,
            toggle: add_rectangle || has("EditorAddOrRemoveCaret"),
            rectangle_to: has("EditorCreateRectangularSelection"),
        }
    }
}

/// The character at a column, the one before it if the column is inside a tab, or with `lean` the one after
/// (`logicalPositionToOffset`, `leanToNextLogicalPosition`).
fn character(text: &str, column: usize, lean: bool, tab: usize) -> usize {
    let mut at = 0;
    for (index, ch) in text.chars().enumerate() {
        let next = advance(at, ch, tab);
        if at >= column || next > column {
            return index + usize::from(at < column && lean);
        }
        at = next;
    }
    text.chars().count()
}

/// `calcBlockSelectionState`: each line's caret with what it selects, from the first corner's line on. Lines that select nothing
/// are left out when others do. Where both corners are past a line's end its caret is too.
fn rectangle(doc: &Document, start: Place, end: Place) -> Vec<Span> {
    let last = doc.line_count() - 1;
    let (first, last) = (start.0.min(last), end.0.min(last));
    let span = |line: usize| {
        let text = doc.line(line);
        let (width, tab) = (visual_column(&text, doc.tab_size()), doc.tab_size());
        let past = start.1.min(end.1).saturating_sub(width);
        if past > 0 {
            let caret = Position { line, column: text.chars().count() + past };
            return (caret, caret);
        }
        let (from, to) = (start.1.min(width), end.1.min(width));
        let at = |column, lean| Position { line, column: character(&text, column, lean, tab) };
        (at(from, to < from), at(to, from < to))
    };
    let mut spans: Vec<_> = if first <= last { (first..=last).map(span).collect() } else { (last..=first).rev().map(span).collect() };
    if spans.iter().any(|(a, b)| a != b) {
        spans.retain(|(a, b)| a != b);
    }
    spans
}

impl Editor {
    /// The place under the mouse, which may be past the line's end (`xyToLogicalPosition`).
    pub(super) fn place_at(&self, point: Point<Pixels>, on_character: bool, window: &Window, cx: &App) -> Place {
        let metrics = self.metrics(cx);
        let bounds = self.painted.get();
        let projection = self.projection(cx);
        let doc = projection.as_ref().map_or(&self.document, |view| &view.doc);
        let row = ((point.y - bounds.origin.y + self.scroll.y) / metrics.line_height_px()).floor().max(0.) as usize;
        let line = row.min(doc.line_count() - 1);
        let line = projection.as_ref().map_or(line, |view| view.text_row(line));
        let x = point.x - self.text_left(bounds, &self.gutter(cx), cx) + self.scroll.x;
        let freedom = caret_moves::Freedom { past_end: true, on_character, ..self.freedom(cx) };
        let spot = self.free_spot_in_row(line, x, freedom, window, cx);
        let past = spot.place.column.saturating_sub(doc.line_len(line));
        let visual = Position { line, column: spot.place.column - past };
        let logical = projection.as_ref().map_or(visual, |view| view.logical(visual));
        (logical.line, self.document.visual_column(logical.line, logical.column) + past + spot.in_tab)
    }

    /// `processMousePressed` for the shortcuts with several carets. Whether the press was one.
    pub(super) fn press_carets(&mut self, event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let clicks = event.click_count;
        let created = clicks > 1 && self.press.as_ref().is_some_and(|press| press.created);
        let in_gutter = self.gutter_area(event.position, cx).is_some();
        let gesture =
            if self.embedded.is_some() || in_gutter { Gesture::default() } else { Gesture::of(event.modifiers, event.button, cx) };
        let press = Press {
            button: event.button,
            in_gutter,
            from: self.place_at(event.position, false, window, cx),
            before: if gesture.toggle { self.carets() } else { Vec::new() },
            created,
            dragged: false,
            target: None,
        };
        let from = press.from;
        self.press = Some(press);
        if !gesture.toggle && !gesture.rectangle_to {
            return false;
        }
        self.drag = Some(Granularity::Character);
        let position = self.place_in_text(self.place_under(event.position, window, cx));
        if gesture.rectangle_to {
            // From the first caret's selection to here.
            let anchor = self.carets()[0].lead;
            let anchor = (anchor.line, crate::column::logical(&self.document, anchor));
            let spot = self.place_under(event.position, window, cx);
            let end = (from.0, crate::column::logical(&self.document, spot.place) + spot.in_tab);
            let spans = rectangle(&self.document, anchor, end);
            self.set_dragged_carets(spans, cx);
        } else if clicks == 1 {
            let spot = self.place_under(event.position, window, cx);
            let created = self.click_caret(spot.place, cx);
            if created {
                self.put_beside(spot);
            }
            self.press.as_mut().unwrap().created = created;
        } else if created && event.button == MouseButton::Left {
            if clicks == 2 {
                let (start, end) = self.clicked_word(position, cx);
                self.drag = Some(Granularity::Word(start, end));
                self.anchor = Some(start);
                self.without_scrolling(|this| this.move_caret(end, cx));
            } else {
                self.select_clicked_line(self.place_under(event.position, window, cx), cx);
            }
            self.merge_carets();
        }
        true
    }

    /// Where a drag is when the mouse is at `point`: beside the text if it started in the gutter.
    pub(super) fn dragged_to(&self, point: Point<Pixels>, cx: &App) -> Point<Pixels> {
        if !self.press.as_ref().is_some_and(|press| press.in_gutter) {
            return point;
        }
        gpui::point(self.text_left(self.painted.get(), &self.gutter(cx), cx) - self.scroll.x, point.y)
    }

    /// The part of `processMouseDragged` for several carets. Whether the mouse drags them, or nothing.
    pub(super) fn drag_carets(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(gesture) = self.drag_gesture(event.modifiers, cx) else { return false };
        let created = self.press.as_ref().is_some_and(|press| press.created);
        if self.column_mode && !created {
            return false;
        }
        if !gesture.rectangle && gesture.toggle && !created {
            // After removing a caret.
            return true;
        }
        if !gesture.rectangle && !gesture.toggle {
            self.press.as_mut().unwrap().target = None;
            // The primary caret goes on from the first one's selection (`getLeadCaret`).
            if let Some(first) = self.secondary.first() {
                self.anchor = Some(first.0);
            }
            return false;
        }
        let place = self.place_at(self.dragged_to(event.position, cx), self.has_block_caret(cx), window, cx);
        let press = self.press.as_mut().unwrap();
        press.target = Some((place, gesture.rectangle || gesture.add_rectangle));
        if press.dragged || place != press.from {
            press.dragged = true;
            self.select_carets_to_target(cx);
        }
        true
    }

    fn drag_gesture(&self, modifiers: gpui::Modifiers, cx: &App) -> Option<Gesture> {
        let press = self.press.as_ref()?;
        Some(if self.embedded.is_some() { Gesture::default() } else { Gesture::of(modifiers, press.button, cx) })
    }

    /// The scrolling timer's step while several carets are dragged past the view's edge. Whether they are.
    pub(super) fn drag_carets_tick(&mut self, across: i32, down: i32, cx: &mut Context<Self>) -> bool {
        let last = self.document.line_count() - 1;
        let Some((place, _)) = self.press.as_mut().and_then(|press| press.target.as_mut()) else { return false };
        place.0 = place.0.saturating_add_signed(down as isize).min(last);
        place.1 = place.1.saturating_add_signed(across as isize);
        let (line, column) = *place;
        self.select_carets_to_target(cx);
        let column = character(&self.document.line(line), column, false, self.document.tab_size());
        let caret = std::mem::replace(&mut self.caret, Position { line, column });
        self.scroll_to_caret(cx);
        self.caret = caret;
        true
    }

    /// `createSelectionTill`.
    fn select_carets_to_target(&mut self, cx: &mut Context<Self>) {
        let Some(press) = &self.press else { return };
        let Some((target, is_rectangle)) = press.target else { return };
        let mut spans = press.before.clone();
        if is_rectangle {
            spans.extend(rectangle(&self.document, press.from, target).into_iter().map(CaretState::from));
        } else {
            let tab = self.document.tab_size();
            let at = |place: Place| Position { line: place.0, column: character(&self.document.line(place.0), place.1, false, tab) };
            let to = at(target);
            let span = match self.drag {
                Some(Granularity::Word(start, end)) => {
                    if to < start {
                        (end, to)
                    } else {
                        (start, to.max(end))
                    }
                }
                Some(Granularity::Line(line)) => {
                    let (start, end) = self.line_range(line);
                    if to < start { (end, Position { column: 0, ..to }) } else { (start, self.line_range(to.max(end).line).1) }
                }
                _ => (at(press.from), to),
            };
            spans.push(span.into());
        }
        self.set_dragged_carets(spans, cx);
    }

    /// `setCaretsAndSelections`: the last one is the primary one.
    fn set_dragged_carets<C: Into<CaretState>>(&mut self, mut spans: Vec<C>, cx: &mut Context<Self>) {
        if spans.len() > MAX_CARET_COUNT {
            spans.truncate(MAX_CARET_COUNT);
            self.max_carets_hint(cx);
        }
        self.desired_x = None;
        let primary = spans.len() - 1;
        let mut spans: Vec<CaretState> = spans.into_iter().map(Into::into).collect();
        if !self.has_virtual_space(cx) {
            spans.iter_mut().for_each(|own| *own = own.moved(|at| self.in_text(at)));
        }
        self.put_carets(spans, primary);
        self.merge_carets();
        self.without_scrolling(|this| this.move_caret(this.caret, cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_leave_out_lines_that_are_too_short() {
        let doc = Document::from_text("first line\nab\n\tindented\nlast");
        let spans = |start, end| rectangle(&doc, start, end).iter().map(|(a, b)| (a.line, a.column, b.column)).collect::<Vec<_>>();
        assert_eq!(spans((0, 1), (3, 3)), [(0, 1, 3), (1, 1, 2), (2, 0, 1), (3, 1, 3)]);
        // Upwards and to the left, as dragged.
        assert_eq!(spans((3, 9), (0, 3)), [(3, 4, 3), (2, 6, 0), (0, 9, 3)]);
        // Nothing is selected: a caret in each line, or past its end.
        assert_eq!(spans((0, 3), (1, 3)), [(0, 3, 3), (1, 3, 3)]);
        assert_eq!(spans((1, 7), (2, 5)), [(1, 5, 5), (2, 4, 2)][1..]);
    }
}
