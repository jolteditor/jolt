// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (processMousePressed, processMouseDragged, handleDrop)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorTransferHandler.java

//! Dragging the selected text to another place, to another editor or to another program, and text from there to an editor.

use gpui::{ImageFrame, MouseUpEvent, RenderImage, Rgba, Size, canvas};
use jolt_ui::drag_image::{DragLook, DragWindow};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::text_drag::{self, TextDrag};

use super::carets::Change;
use super::*;
use crate::GeneralSettings;
use crate::smart_keys::Edit as SmartEdit;

/// `EditorTransferHandler.OUTLINE_STROKE_WIDTH`.
const OUTLINE_WIDTH: f32 = 2.;
/// A press on the selected text, which drags it once the mouse moves (`myKeepSelectionOnMousePress`).
#[derive(Clone, Copy)]
pub(super) struct Kept {
    at: Position,
    /// Where on the window.
    point: Point<Pixels>,
    dragged: bool,
    /// The part of the selection in view, there too, once it is dragged. Shown on macOS only, as in `exportAsDrag`.
    outline: Option<Bounds<Pixels>>,
}

/// `createOutlineImage`.
struct Outline;

impl Render for Outline {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            |bounds, _, window, _| {
                // The stroke's right and bottom sides end a pixel inside the image.
                let size = gpui::size((bounds.size.width - px(1.)).max(px(1.)), (bounds.size.height - px(1.)).max(px(1.)));
                let (color, clear) = (jolt_ui::color_util::gray(), gpui::transparent_black());
                window.paint_quad(gpui::quad(
                    Bounds::new(bounds.origin, size),
                    px(0.),
                    clear,
                    px(OUTLINE_WIDTH),
                    color,
                    gpui::BorderStyle::Solid,
                ));
            },
        )
        .size_full()
    }
}

/// [`Outline`] of `size` as an image, for the system.
fn outline_image(size: Size<Pixels>, scale: f32) -> Option<RenderImage> {
    let device = |length: f32| (length * scale).round() as u32;
    let (width, height) = (device(size.width.into()).max(1), device(size.height.into()).max(1));
    let (right, bottom) = (width.saturating_sub(device(1.)), height.saturating_sub(device(1.)));
    let stroke = device(OUTLINE_WIDTH);
    let gray = Rgba::from(jolt_ui::color_util::gray());
    let gray = [gray.b, gray.g, gray.r, gray.a].map(|part| (part * 255.).round() as u8);
    let is_drawn = |x: u32, y: u32| {
        let is_inside = x >= stroke && y >= stroke && x + stroke < right && y + stroke < bottom;
        x < right && y < bottom && !is_inside
    };
    let pixels = (0..height).flat_map(|y| (0..width).flat_map(move |x| if is_drawn(x, y) { gray } else { [0; 4] })).collect();
    let frame = ImageFrame::from_bgra(width, height, pixels, Duration::ZERO).ok()?;
    Some(RenderImage::from_frames([frame]))
}

/// The changes that put `text`, `pasted` at `to`, there with the caret before it and it selected, and that remove it from where it was.
fn moved(pasted: SmartEdit, to: usize, text: &str, from: Option<(usize, usize)>) -> Vec<Change> {
    // Not over what goes away.
    let overlaps = from.is_some_and(|(start, end)| pasted.range.start < end && start < pasted.range.end);
    let pasted = if overlaps { SmartEdit::new(to..to, text.to_owned(), text.chars().count()) } else { pasted };
    // Its indentation stands for the one that was there.
    let indent = if pasted.range.is_empty() { 0 } else { pasted.text.chars().take_while(|c| matches!(c, ' ' | '\t')).count() };
    let mut changes = vec![Change {
        range: pasted.range,
        text: pasted.text,
        caret: Some(indent),
        selects: Some((indent as isize, pasted.caret as isize)),
    }];
    changes.extend(from.map(|(start, end)| Change { range: start..end, text: String::new(), caret: None, selects: None }));
    changes.sort_by_key(|change| change.range.start);
    changes
}

impl Editor {
    /// Whether a press is on the selected text and so keeps it selected.
    pub(super) fn keep_selection(&mut self, event: &MouseDownEvent, at: Position, window: &Window, cx: &mut Context<Self>) -> bool {
        let modifiers = event.modifiers;
        let extends = modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform;
        let single = event.button == MouseButton::Left && event.click_count == 1;
        // A press moves the caret, and with sticky selection that selects.
        if !single
            || self.sticky_start.is_some()
            || extends
            || self.embedded.is_some()
            || self.block().is_some()
            || !GeneralSettings::get(cx).drag_text
        {
            return false;
        }
        let in_gutter = event.position.x < self.text_left(self.painted.get(), &self.gutter(cx), cx);
        let Some((start, end)) = self.selection().filter(|_| !in_gutter) else { return false };
        // `isPointAfterSelectionEnd`.
        let after = event.position.x > self.x_of(self.visual_end(end, cx), window, cx)
            && self.place_at(event.position, false, window, cx) > (end.line, crate::column::logical(&self.document, end));
        if at < start || at > end || at == end && after {
            return false;
        }
        self.kept = Some(Kept { at, point: event.position, dragged: false, outline: None });
        self.show_drop_caret(at, cx);
        true
    }

    fn visual(&self, position: Position, cx: &App) -> Position {
        self.projection(cx).map_or(position, |view| view.visual(position))
    }

    fn visual_end(&self, position: Position, cx: &App) -> Position {
        self.projection(cx).map_or(position, |view| view.visual_end(position))
    }

    fn show_drop_caret(&mut self, at: Position, cx: &mut Context<Self>) {
        self.drop_caret = Some(at);
        self.restart_blink(cx);
        cx.notify();
    }

    /// The mouse moved with the selected text pressed. Whether it was.
    pub(super) fn drag_kept(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(kept) = self.kept else { return false };
        if event.pressed_button != Some(MouseButton::Left) {
            self.kept = None;
            text_drag::end(cx);
            return true;
        }
        if !kept.dragged && event.position != kept.point {
            let outline = if cfg!(target_os = "macos") { self.selection_outline(window, cx) } else { None };
            self.kept = Some(Kept { dragged: true, outline, ..kept });
            // The caret of the editor that the text goes to, if another one, glides.
            self.caret_animation.borrow_mut().motion.is_dragged = true;
            self.start_text_drag(kept, window, cx);
        }
        text_drag::move_image(event.position, window, cx);
        let outline = self.kept.and_then(|kept| kept.outline);
        let image = |window: &Window| outline.and_then(|at| Some((outline_image(at.size, window.scale_factor())?, at)));
        let this = cx.weak_entity();
        let ended = move |cx: &mut App| _ = this.update(cx, |this, cx| this.release_kept(cx));
        text_drag::leave(event.position, window, image, ended, cx);
        true
    }

    /// `exportAsDrag`, `createTransferable`.
    fn start_text_drag(&mut self, kept: Kept, window: &mut Window, cx: &mut Context<Self>) {
        let (start, end) = self.selected_chars();
        let outline = self.kept.and_then(|kept| kept.outline);
        let image = outline.map(|outline| {
            let look = DragLook { opacity: 1., shadow: false, radius: None };
            let content = cx.new(|_| Outline);
            (DragWindow::open_at(content, outline, look, window, cx), outline)
        });
        let text = self.document.text(start, end);
        let (source, stays) = (cx.weak_entity(), self.viewer || self.is_write_protected());
        let remove = {
            let (source, text) = (source.clone(), text.clone());
            move |window: &mut Window, cx: &mut App| {
                source.update(cx, |source, cx| source.remove_dragged_out((start, end), text.clone(), window, cx)).ok();
            }
        };
        TextDrag::start(text, source.into(), start..end, stays, remove, cx);
        self.is_over(cx);
        if let Some((image, outline)) = image {
            text_drag::set_image(image, outline, kept.point, cx);
        }
    }

    /// Its caret shows where dragged text would go, until the drag ends.
    fn is_over(&self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let ended = move |cx: &mut App| {
            let hide = |editor: &mut Self, cx: &mut Context<Self>| {
                editor.drop_caret = None;
                cx.notify();
            };
            this.update(cx, hide).ok();
        };
        text_drag::is_over(cx.entity_id(), ended, cx);
    }

    /// `visibleSelectionOutline`: around the parts of the selection in view, on the window.
    fn selection_outline(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let (start, end) = self.selection()?;
        let bounds = self.painted.get();
        let height = self.metrics(cx).line_height_px();
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |view| &view.doc);
        let (start, end) = (self.visual(start, cx), self.visual_end(end, cx));
        // Of a line break at the end, only its own line.
        let last_line = if end.column == 0 && end.line > start.line { end.line - 1 } else { end.line };
        let first = start.line.max((self.scroll.y / height).floor() as usize);
        let last = last_line.min(((self.scroll.y + bounds.size.height - px(1.)) / height).floor().max(0.) as usize);
        let part = |line: usize| {
            let from = if line == start.line { start.column } else { 0 };
            let to = if line == end.line { end.column } else { document.line_len(line) };
            let y = bounds.origin.y + height * line as f32 - self.scroll.y;
            let x = |column| self.x_of(Position { line, column }, window, cx);
            Bounds::from_corners(point(x(from), y), point(x(to), y + height))
        };
        let outline = (first..=last).map(part).reduce(|a, b| a.union(&b))?;
        let left = self.text_left(bounds, &self.gutter(cx), cx);
        let outline = outline.intersect(&Bounds::from_corners(point(left, bounds.top()), bounds.bottom_right()));
        let whole = |length: Pixels| length.floor().max(px(1.));
        Some(Bounds::new(outline.origin.map(|at| at.floor()), outline.size.map(whole)))
    }

    /// `dragOver`: the dragged text is over this editor, whose caret goes there.
    pub(super) fn text_dragged_over(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if text_drag::dragged(cx).is_none() {
            return;
        }
        self.is_over(cx);
        let at = self.place_under(event.position, window, cx).place;
        self.show_drop_caret(at, cx);
        // `ScrollType.RELATIVE`.
        let caret = std::mem::replace(&mut self.caret, at);
        self.scroll_to_caret(cx);
        self.caret = caret;
        if !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
            cx.emit(EditorEvent::DragFocused);
        }
    }

    /// `handleDrop`: the text goes to this editor, then away from where it was unless it is copied (`exportDone`).
    pub(super) fn drop_text(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer || event.button != MouseButton::Left || text_drag::dragged(cx).is_none() {
            return;
        }
        let at = self.place_under(event.position, window, cx).place;
        let to = self.char_index(at);
        let drag = text_drag::take(cx).unwrap();
        self.drop_caret = None;
        let source = drag.source.as_ref().and_then(|source| source.upgrade()).and_then(|source| source.downcast::<Self>().ok());
        let (start, end) = (drag.range.start, drag.range.end);
        // The other half of a split shows the same text.
        let own = source.is_some_and(|source| source == cx.entity() || Arc::ptr_eq(&source.read(cx).document, &self.document));
        if own && (start..end).contains(&to) {
            return;
        }
        let removes = drag.moves(event.modifiers);
        // The drag ends here, although the file may have to be made writable first.
        let (range, text, remove) = ((start, end), drag.text, drag.remove);
        let put = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.secondary.clear();
            this.desired_x = None;
            // What comes from elsewhere goes past the line's end where it is dropped there, the editor's own to the end.
            let filler = if own { String::new() } else { this.filler(at, cx) };
            let pasted = this.pasted(to..to, &text, None, cx);
            let name = ActionTexts::message("messages.EditorBundle", "paste.command.name", &[], cx);
            let mut changes = moved(pasted, to, &text, (own && removes).then_some(range));
            if !filler.is_empty() {
                changes.insert(0, Change { range: to..to, text: filler, caret: None, selects: None });
            }
            this.in_named_command(name, |this| this.replace_at_carets(changes, false, cx));
            this.scroll_to_caret(cx);
            if !own && removes {
                window.defer(cx, move |window, cx| remove(window, cx));
            }
        };
        self.request_writing(true, put, window, cx);
    }

    /// `removeDraggedOutFragment`.
    fn remove_dragged_out(&mut self, (start, end): (usize, usize), text: String, window: &mut Window, cx: &mut Context<Self>) {
        let remove = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            if end <= this.document.len_chars() && this.document.text(start, end) == text {
                let name = ActionTexts::message("messages.EditorBundle", "move.selection.command.name", &[], cx);
                this.in_named_command(name, |this| this.edit(start, end, "", false, cx));
            }
        };
        self.change_with_access(remove, window, cx);
    }

    /// The mouse button was let go with the selected text pressed. Whether it was.
    pub(super) fn release_kept(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(kept) = self.kept.take() else { return false };
        self.drop_caret = None;
        self.caret_animation.borrow_mut().motion.is_dragged = false;
        if !kept.dragged {
            // A click takes the selection away.
            self.without_scrolling(|this| this.set_caret(kept.at, false, cx));
        }
        // After the editor under the mouse, which may be painted later, has taken the text.
        cx.defer(text_drag::end);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_ends_a_pixel_inside_of_its_image() {
        let image = outline_image(size(px(8.), px(7.)), 1.).expect("an image");
        let rows: Vec<String> = image
            .as_bytes(0)
            .expect("its pixels")
            .chunks(8 * 4)
            .map(|row| row.chunks(4).map(|pixel| if pixel == [128, 128, 128, 255] { '#' } else { '.' }).collect())
            .collect();
        assert_eq!(rows, ["#######.", "#######.", "##...##.", "##...##.", "#######.", "#######.", "........"]);
        let image = outline_image(size(px(8.), px(7.)), 2.).expect("an image");
        assert_eq!(image.size(0).map(i32::from), size(16, 14));
        assert!(outline_image(size(px(1.), px(1.)), 1.).is_some());
    }

    #[gpui::test]
    fn takes_text_from_other_programs(cx: &mut gpui::TestAppContext) {
        use gpui::FileDropEvent;
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("one\ntwo\nthree")), window, cx));
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let cx = &mut cx;
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        draw(cx);
        let start_of = |line: usize, cx: &mut gpui::VisualTestContext| {
            window
                .update(cx, |editor, _, cx| {
                    let (bounds, height) = (editor.painted.get(), editor.metrics(cx).line_height_px());
                    let left = editor.text_left(bounds, &editor.gutter(cx), cx);
                    point(left, bounds.top() + height * (line as f32 + 0.5) - editor.scroll.y)
                })
                .unwrap()
        };
        let read =
            |cx: &mut gpui::VisualTestContext| window.update(cx, |editor, _, _| (editor.document.contents(), editor.drop_caret)).unwrap();
        let (second, third) = (start_of(1, cx), start_of(2, cx));
        let entered = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(FileDropEvent::TextEntered { position: second, text: gpui::ExternalText("new\r\n".into()) });
            draw(cx);
        };
        entered(cx);
        assert_eq!(read(cx), ("one\ntwo\nthree".into(), Some(Position { line: 1, column: 0 })));
        cx.simulate_event(FileDropEvent::Pending { position: third });
        assert_eq!(read(cx).1, Some(Position { line: 2, column: 0 }));
        cx.simulate_event(FileDropEvent::Exited);
        draw(cx);
        assert_eq!(read(cx), ("one\ntwo\nthree".into(), None));

        entered(cx);
        cx.simulate_event(FileDropEvent::Submit { position: second });
        draw(cx);
        assert_eq!(read(cx), ("one\nnew\ntwo\nthree".into(), None));
        assert!(cx.update(|_, cx| text_drag::dragged(cx).is_none()));
    }

    #[test]
    fn moves_text_both_ways() {
        let ranges = |changes: Vec<Change>| changes.into_iter().map(|change| (change.range, change.text)).collect::<Vec<_>>();
        assert_eq!(
            ranges(moved(SmartEdit::new(9..9, "ab".into(), 2), 9, "ab", Some((2, 4)))),
            [(2..4, String::new()), (9..9, "ab".into())]
        );
        assert_eq!(
            ranges(moved(SmartEdit::new(1..1, "ab".into(), 2), 1, "ab", Some((2, 4)))),
            [(1..1, "ab".into()), (2..4, String::new())]
        );
        assert_eq!(ranges(moved(SmartEdit::new(1..1, "ab".into(), 2), 1, "ab", None)), [(1..1, "ab".into())]);
    }
}
