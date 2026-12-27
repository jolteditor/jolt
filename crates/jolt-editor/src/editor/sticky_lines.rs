// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/VisualStickyLines.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/StickyLinesManager.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLinesPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLineComponent.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLineColors.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLineShadowBorder.kt
// - platform/platform-tests/testSrc/com/intellij/openapi/editor/impl/StickyLinesTest.java

//! The first lines of what the view is in, over the top of the text (`StickyLinesPanel`).

use gpui::{ClickEvent, linear_color_stop, linear_gradient};

use super::*;
use crate::EditorSettings;

/// `VisualStickyLines.scopeMinSize`, in rows.
const LEAST_ROWS: usize = 5;
/// Nothing sticks while the view is less than this far down (`StickyLinesManager.visibleAreaChanged`).
const LEAST_TOP: i32 = 3;
/// The line under them (`LineBorder(null, 1)`).
const BORDER: i32 = 1;

/// The shadow's height in lines and its color's alpha, in a light and in a dark scheme (`StickyLineColors`).
const SHADOW_LIGHT: (f64, f32) = (0.17, 8. / 255.);
const SHADOW_DARK: (f64, f32) = (0.25, 32. / 255.);

/// A part of the text whose first line may stick, in rows (`VisualStickyLine`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StickyLine {
    primary: usize,
    /// The row it ends in.
    scope: usize,
    /// Where a click leads.
    offset: usize,
}

/// The visible area, and how many lines may stick in it.
#[derive(Clone, Copy)]
struct View {
    top: i32,
    height: i32,
    line_height: i32,
    limit: usize,
}

/// The lines that stick with their places from the view's top, and how high they are together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Placed {
    lines: Vec<(StickyLine, i32)>,
    height: i32,
}

/// `logicalToVisualLines`: of those in one row the first counts, even if it is too small to stick.
fn shown_lines(all: impl Iterator<Item = StickyLine>) -> Vec<StickyLine> {
    let mut rows = std::collections::HashSet::new();
    let mut lines: Vec<_> = all.filter(|line| rows.insert(line.primary)).collect();
    lines.retain(|line| line.scope + 1 >= line.primary + LEAST_ROWS);
    lines.sort_by_key(|line| line.primary);
    lines
}

/// `setYLocation`.
fn placed(lines: &[StickyLine], view: View) -> Placed {
    let View { top, height, line_height, limit } = view;
    let mut placed = Placed::default();
    let is_too_big = |panel: i32| panel + 2 * line_height > height / 2;
    if is_too_big(0) {
        return placed;
    }
    for line in lines {
        let (start, end) = ((line.primary as i32 + 1) * line_height, line.scope as i32 * line_height);
        let bottom = top + placed.height + line_height;
        if start >= bottom || bottom > end + line_height {
            continue;
        }
        // How far what it is the first line of pushes it up.
        let overlap = (bottom - end).max(0);
        let y = placed.height - overlap;
        placed.height += line_height - overlap;
        if line_height > overlap {
            placed.lines.push((*line, y));
        }
        if overlap > 0 || placed.lines.len() >= limit || is_too_big(placed.height) {
            break;
        }
    }
    placed
}

/// The scopes at the view's top as lines and a place for a click, and what they were found for.
struct Found {
    version: (u64, bool),
    range: std::ops::Range<usize>,
    lines: Rc<Vec<(usize, usize, usize)>>,
}

/// What the mouse is over (`StickyLineComponent.isHovered`, `isGutterHovered`), by the panel's line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hovered {
    Text(usize),
    Gutter(usize),
}

#[derive(Default)]
pub(super) struct StickyLines {
    found: RefCell<Option<Found>>,
    /// Those last shown, and the view's top then.
    shown: (Placed, i32),
    hovered: Option<Hovered>,
    /// Where the mouse was when they last changed.
    mouse: Point<Pixels>,
    /// The one that appeared under the mouse then. It hears of the mouse once that moves (`MOUSE_ENTERED`).
    entering: Option<usize>,
    /// The one that the mouse was last in, and where. It isn't entered again if it goes and comes back under the mouse.
    entered: Option<(usize, Point<Pixels>)>,
    /// The colors of each one's text, by its place.
    highlights: Vec<(usize, highlighting::Cache)>,
}

impl Editor {
    /// `createStickyLinesPanel` and `areStickyLinesShown`.
    fn has_sticky_lines(&self, settings: &EditorSettings) -> bool {
        let language = self.document.syntax().and_then(|syntax| syntax.language().of_scopes());
        self.kind == EditorKind::MainEditor
            && self.embedded.is_none()
            && !self.mirrored
            && settings.sticky_lines
            && language.is_some_and(|language| !settings.languages_without_sticky_lines.contains(language.name))
    }

    /// The scopes that touch the lines from `first` to `last` (`processStickyLines`).
    fn sticky_scopes(&self, first: usize, last: usize) -> Rc<Vec<(usize, usize, usize)>> {
        let document = &self.document;
        let Some(version) = document.syntax().map(jolt_syntax::Syntax::version) else { return Rc::default() };
        let range = document.char_index(first, 0)..document.char_index(last, document.line_len(last));
        let mut found = self.sticky.found.borrow_mut();
        if let Some(found) = found.as_ref().filter(|found| found.version == version && found.range == range) {
            return found.lines.clone();
        }
        let line = |offset| self.position_of(offset).line;
        let scopes = document.scopes(range.clone()).into_iter();
        let lines = Rc::new(scopes.map(|scope| (line(scope.start), line(scope.end), scope.start)).collect());
        *found = Some(Found { version, range, lines: Rc::clone(&lines) });
        lines
    }

    /// What the panel shows with the view at `top`.
    fn placed_sticky_lines(&self, top: i32, cx: &App) -> Placed {
        let settings = EditorSettings::get(cx);
        if top < LEAST_TOP || !self.has_sticky_lines(&settings) {
            return Placed::default();
        }
        let line_height = self.metrics(cx).line_height;
        let height = f32::from(self.painted.get().size.height) as i32;
        let view = View { top, height, line_height, limit: settings.sticky_lines_limit };
        let projection = self.projection(cx);
        // `collectLogical`.
        let line_at = |y: i32| {
            let row = (y / line_height) as usize;
            match &projection {
                None => row.min(self.document.line_count() - 1),
                Some(shown) => {
                    let row = shown.text_row(row.min(shown.doc.line_count() - 1));
                    shown.logical(Position { line: row, column: 0 }).line
                }
            }
        };
        let bottom = top + line_height * view.limit as i32 + BORDER;
        let row = |line| projection.as_ref().map_or(line, |shown| shown.visual(Position { line, column: 0 }).line);
        let scopes = self.sticky_scopes(line_at(top), line_at(bottom));
        let lines = scopes.iter().map(|&(first, last, offset)| StickyLine { primary: row(first), scope: row(last), offset });
        placed(&shown_lines(lines), view)
    }

    /// `StickyLinesManager.suppressHintForLine`: whether the panel shows a line, or one next to it.
    pub(super) fn is_near_sticky_line(&self, line: usize, cx: &App) -> bool {
        let projection = self.projection(cx);
        let line_of = |row: usize| match &projection {
            None => row,
            Some(shown) => shown.logical(Position { line: shown.text_row(row), column: 0 }).line,
        };
        let placed = self.placed_sticky_lines(f32::from(self.scroll.y) as i32, cx);
        placed.lines.iter().any(|(sticky, _)| line_of(sticky.primary).abs_diff(line) <= 1)
    }

    /// `EditorImpl.getStickyLinesPanelHeight`: as the panel is, for the place that the view stands at.
    pub(super) fn sticky_lines_height(&self, cx: &App) -> i32 {
        self.placed_sticky_lines(f32::from(self.standing_scroll(cx).y) as i32, cx).height
    }

    /// What the panel shows now. Lines that moved aren't hovered until the mouse enters one again (`StickyLineComponent.setLine`).
    fn update_sticky_lines(&mut self, mouse: Point<Pixels>, cx: &App) {
        let top = f32::from(self.scroll.y) as i32;
        let shown = (self.placed_sticky_lines(top, cx), top);
        if self.sticky.shown != shown {
            self.sticky.shown = shown;
            self.sticky.hovered = None;
            self.sticky.mouse = mouse;
        }
        let mut known = std::mem::take(&mut self.sticky.highlights);
        let of_line = |(line, _): &(StickyLine, i32)| {
            let known = known.iter_mut().find(|(offset, _)| *offset == line.offset);
            (line.offset, known.map(|(_, cache)| Rc::clone(cache)).unwrap_or_default())
        };
        self.sticky.highlights = self.sticky.shown.0.lines.iter().map(of_line).collect();
    }

    /// The panel, over an editor that `frame` shows.
    pub(super) fn render_sticky_lines(
        &mut self,
        frame: &Frame,
        gutter: GutterLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.update_sticky_lines(window.mouse_position(), cx);
        let Placed { lines, height } = self.sticky.shown.0.clone();
        if height == 0 {
            return None;
        }
        let scheme = frame.scheme.clone();
        let background = hsla(scheme.default_background());
        let color = |key: &str| scheme.color(key).map_or(background, hsla);
        let line_height = self.metrics(cx).line_height;
        // An earlier line covers a later one that is pushed up (`StickyLineComponents`).
        let rows = lines.into_iter().enumerate().rev().map(|(index, (line, y))| {
            let is_hovered = self.sticky.hovered == Some(Hovered::Text(index));
            let mut frame = self.sticky_frame(frame, line.primary, cx);
            frame.highlights = Rc::clone(&self.sticky.highlights[index].1);
            div()
                .id(("sticky-line", index))
                .absolute()
                .left_0()
                .top(px(y as f32))
                .w_full()
                .h(px(line_height as f32))
                .overflow_hidden()
                .bg(color(if is_hovered { "STICKY_LINES_HOVERED_COLOR" } else { "STICKY_LINES_BACKGROUND" }))
                // `forwardToScrollPane`: the wheel scrolls the editor.
                .block_mouse_except_scroll()
                .on_hover(cx.listener(move |this, is_inside: &bool, window, cx| {
                    let mouse = window.mouse_position();
                    let has_moved = mouse != this.sticky.mouse;
                    let was_inside = this.sticky.entered == Some((index, mouse));
                    this.sticky.entering = (*is_inside && !has_moved && !was_inside).then_some(index);
                    this.hover_sticky_line((*is_inside && has_moved).then_some(Hovered::Text(index)), cx);
                }))
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button.is_none() {
                        this.move_over_sticky_line(index, event.position, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click_sticky_line))
                .on_click(cx.listener(move |this, event, window, cx| this.click_sticky_line(line.offset, event, window, cx)))
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        this.click_sticky_line(line.offset, event, window, cx);
                    }
                }))
                .child(frame.canvas(gutter, false))
        });
        let (factor, alpha) = if jolt_ui::color_util::is_dark(background) { SHADOW_DARK } else { SHADOW_LIGHT };
        let shadow = (factor * f64::from(line_height)) as i32;
        let black = |alpha| gpui::hsla(0., 0., 0., alpha);
        let gradient = linear_gradient(180., linear_color_stop(black(alpha), 0.), linear_color_stop(black(0.), 1.));
        // Under the vertical scroll bar, unless that has its own room (`getViewportAreaRight`).
        let right = if scrollbar::style(cx) == scrollbar::Style::Legacy { self.bar_width(cx) } else { px(0.) };
        let part = |top: i32, height: i32| div().absolute().left_0().top(px(top as f32)).w_full().h(px(height as f32));
        let panel = div()
            .absolute()
            .left_0()
            .right(right)
            .top_0()
            .h(px((height + BORDER + shadow) as f32))
            .cursor_default()
            .child(part(0, height).overflow_hidden().children(rows))
            .child(part(height, BORDER).bg(color("STICKY_LINES_BORDER_COLOR")))
            .child(part(height + BORDER, shadow).bg(gradient));
        Some(panel.into_any_element())
    }

    /// A frame of one row, without what `EditorImpl.isStickyLinePainting` leaves out.
    fn sticky_frame(&self, frame: &Frame, row: usize, cx: &App) -> Frame {
        let mut frame = Frame { sticky: true, thumbnail: true, caret_visible: false, ..frame.clone() };
        // `paintText` paints the text's component from its left, wherever the editor is scrolled to.
        frame.scroll = point(px(0.), frame.line_height * row as f32);
        (frame.colors.caret_row, frame.colors.line_number_on_caret_row, frame.colors.separator) = (None, None, None);
        frame.right_margin_shown = false;
        // `SelectionModelImpl.getTextAttributes`.
        frame.colors.selection = frame.colors.selection_inactive;
        // The line markers, but for the one of the pair of braces at the caret (`LineMarkerRendererEx.isSticky`).
        (frame.line_status, frame.tag_lines) = (None, Vec::new());
        let near = self.lines_in_rows(row, row, cx);
        frame.unnumbered = self.unnumbered_lines(&near);
        frame.highlighters = self.painted_highlighters(&near, cx);
        for painted in &mut frame.highlighters {
            (painted.highlighter.gutter, painted.highlighter.area_bar) = (None, None);
        }
        frame
    }

    fn hover_sticky_line(&mut self, hovered: Option<Hovered>, cx: &mut Context<Self>) {
        if self.sticky.hovered != hovered {
            self.sticky.hovered = hovered;
            cx.notify();
        }
    }

    /// `StickyMouseListener.isGutterEvent`.
    fn is_over_sticky_gutter(&self, position: Point<Pixels>, cx: &App) -> bool {
        position.x - self.painted.get().origin.x <= px(self.gutter(cx).width)
    }

    /// `onHover` for `MOUSE_MOVED`: only from the text to the gutter or back.
    fn move_over_sticky_line(&mut self, index: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.sticky.entered = Some((index, position));
        if self.sticky.entering.take() == Some(index) {
            self.hover_sticky_line(Some(Hovered::Text(index)), cx);
        }
        match (self.sticky.hovered, self.is_over_sticky_gutter(position, cx)) {
            (Some(Hovered::Text(_)), true) => self.hover_sticky_line(Some(Hovered::Gutter(index)), cx),
            (Some(Hovered::Gutter(_)), false) => self.hover_sticky_line(Some(Hovered::Text(index)), cx),
            _ => {}
        }
    }

    /// `popupOrNavigate`: in the text, a click goes to the line.
    fn click_sticky_line(&mut self, offset: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_over_sticky_gutter(event.position(), cx) {
            return;
        }
        let from = self.saved_place(cx);
        self.start_command();
        window.focus(&self.focus_handle, cx);
        // `removeSelection(true)`: the other carets stay.
        for (anchor, caret) in &mut self.secondary {
            *anchor = *caret;
        }
        self.set_caret(self.position_of(offset.min(self.document.len_chars())), false, cx);
        self.merge_carets();
        self.scroll_to_caret(cx);
        self.navigated(from, cx);
        cx.notify();
    }

    /// The panel's own menu, or over the gutter that of the line which is there under the panel (`gutterClick`).
    fn right_click_sticky_line(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let position = event.position;
        if self.is_over_sticky_gutter(position, cx) {
            cx.emit(EditorEvent::MousePressed);
            let line = self.position_at(position, window, cx).line;
            window.focus(&self.focus_handle, cx);
            if !self.annotation_popup(position, cx) {
                cx.emit(EditorEvent::GutterPopup { position, line, bookmark: false });
            }
        } else {
            cx.emit(EditorEvent::StickyLinesPopup { position });
        }
        cx.stop_propagation();
    }

    /// For the debug port: each line of the panel with its place, and how high they are together.
    pub fn debug_sticky_lines(&self) -> String {
        let (Placed { lines, height }, top) = &self.sticky.shown;
        let line = |(line, y): &(StickyLine, i32)| format!("{}-{}@{y} to {}", line.primary, line.scope, line.offset);
        format!("top={top} height={height} hovered={:?} [{}]", self.sticky.hovered, lines.iter().map(line).collect::<Vec<_>>().join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE_HEIGHT: i32 = 20;

    fn line(primary: usize, scope: usize) -> StickyLine {
        StickyLine { primary, scope, offset: 0 }
    }

    /// The first rows of those that stick in a view of `StickyLinesTest`'s height, with their places.
    fn places(lines: &[(usize, usize)], top: i32) -> Vec<(usize, i32)> {
        let lines: Vec<_> = lines.iter().map(|&(primary, scope)| line(primary, scope)).collect();
        let placed = placed(&lines, View { top, height: 600, line_height: LINE_HEIGHT, limit: 5 });
        assert_eq!(placed.height, placed.lines.last().map_or(0, |(_, y)| y + LINE_HEIGHT));
        placed.lines.into_iter().map(|(line, y)| (line.primary, y)).collect()
    }

    #[test]
    fn a_line_sticks_until_its_scope_ends() {
        let half = LINE_HEIGHT / 2;
        // `testNoVisualStickyLinesWithNoScrollOffset`, `testVisualStickyLineAtScrollOffset`, `testVisualStickyLineYLocation`.
        assert_eq!(places(&[(0, 1)], 0), []);
        assert_eq!(places(&[(0, 1)], half), [(0, -half)]);
        assert_eq!(places(&[(0, 2)], LINE_HEIGHT), [(0, 0)]);
        // `testTwoVisualLinesYLocation`.
        assert_eq!(places(&[(0, 3), (1, 3)], 1), [(0, 0), (1, LINE_HEIGHT)]);
        // `testOverlappingVisualStickyLines`.
        let overlapping = [(0, 1), (1, 2)];
        assert_eq!(places(&overlapping, half), [(0, -half)]);
        assert_eq!(places(&overlapping, LINE_HEIGHT), []);
        assert_eq!(places(&overlapping, LINE_HEIGHT + 1), [(1, -1)]);
    }

    #[test]
    fn they_take_no_more_than_half_of_the_view() {
        let lines: Vec<_> = (0..9).map(|row| line(row, 100)).collect();
        let count = |height, limit| placed(&lines, View { top: 200, height, line_height: LINE_HEIGHT, limit }).lines.len();
        assert_eq!([count(600, 5), count(600, 2), count(600, 20)], [5, 2, 9]);
        // `testNoVisualLineIfVisibleAreaIsTooSmall`: with room for one more line after them.
        assert_eq!([count(2 * LINE_HEIGHT, 5), count(4 * LINE_HEIGHT, 5), count(6 * LINE_HEIGHT, 5)], [0, 1, 2]);
    }

    #[test]
    fn small_ones_dont_stick() {
        // `testVisualStickyLinesDeduplicated`: the first of a row counts.
        assert_eq!(shown_lines([line(3, 9), line(0, 9), line(0, 20)].into_iter()), [line(0, 9), line(3, 9)]);
        assert_eq!(shown_lines([line(0, 3), line(0, 20), line(5, 8), line(6, 10)].into_iter()), [line(6, 10)]);
    }
}
