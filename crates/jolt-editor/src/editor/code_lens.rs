// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/EditorCodeVisionContext.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/CodeVisionView.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/model/CodeVisionListData.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/model/CodeVisionVisualVerticalPositionKeeper.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/model/ProjectCodeVisionModelImpl.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/popup/CodeVisionContextPopup.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/popup/CodeVisionPopup.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/renderers/BlockCodeVisionInlayRenderer.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/renderers/CodeVisionInlayRendererBase.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/renderers/painters/CodeVisionListPainter.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/renderers/painters/CodeVisionThemeInfoProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/ui/renderers/painters/CodeVisionVisionTextPainter.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/SelectionInlayQueries.kt

//! What is told about the code in rows of their own above its lines, such as how many implementations a trait has
//! ("Code Vision"). A click on one does something. The rows are no part of the text: the caret passes over them.

use std::ops::Range;

use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::text_metrics::java_string_width;

use super::*;

/// `CodeVisionSettings.State.visibleMetricsAboveDeclarationCount`.
const MOST_IN_ROW: usize = 5;
/// As for the hints in the lines.
const DELAY: Duration = Duration::from_millis(300);
const RETRY_DELAY: Duration = Duration::from_secs(1);
const RETRIES: usize = 5;

/// The room that `CodeVisionVisionTextPainter` gives the line under a hovered lens.
const UNDERLINE_HEIGHT: f32 = 5.;

const HIDE_PROVIDER: &str = "!Hide";
const HIDE_ALL: &str = "!HideAll";
const CONFIGURE: &str = "!Settings";

/// Something told about the characters in `range`.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeLens {
    pub range: Range<usize>,
    pub text: SharedString,
    /// What the provider knows it by.
    pub id: usize,
}

/// Knows what to tell about the code in the file.
pub trait CodeLensProvider {
    /// All there is, those of one line in the order to show; none if they can't be told now. None at all if there is no one to
    /// ask.
    fn lenses(&self, cx: &mut App) -> Option<gpui::Task<Option<Vec<CodeLens>>>>;
    /// Does what a click on one does.
    fn run(&self, id: usize, editor: Entity<Editor>, window: &mut Window, cx: &mut App);
}

#[derive(Default)]
pub(super) struct CodeLenses {
    provider: Option<Rc<dyn CodeLensProvider>>,
    /// Sorted by line.
    lenses: Rc<Vec<CodeLens>>,
    /// The text last asked about.
    asked: Option<ropey::Rope>,
    failures: usize,
    request: Option<gpui::Task<()>>,
    /// The one under the mouse.
    hovered: Option<usize>,
    menu: ContextMenu,
}

/// Moves the lenses with a change of the text (`RangeMarkerImpl`): one whose code is replaced goes.
fn follow(lenses: &mut Vec<CodeLens>, start: usize, end: usize, inserted: usize) {
    lenses.retain_mut(|CodeLens { range, .. }| {
        if start < end && start <= range.start && range.end <= end {
            return false;
        }
        let first = if range.start < start {
            range.start
        } else if range.start >= end {
            range.start - (end - start) + inserted
        } else {
            start + inserted
        };
        let last = if range.end <= start {
            range.end
        } else if range.end >= end {
            range.end - (end - start) + inserted
        } else {
            start
        };
        *range = first..last.max(first);
        true
    });
}

/// A lens in a row, from the text's left.
#[derive(Clone)]
pub(super) struct Placed {
    /// Which one it is.
    lens: usize,
    left: f32,
    width: f32,
    text: SharedString,
}

/// The lenses above a line.
#[derive(Clone)]
pub(super) struct LensRow {
    pub row: usize,
    placed: Vec<Placed>,
}

impl LensRow {
    /// Where they end (`BlockCodeVisionInlayRenderer.calcWidthInPixels`).
    pub fn right(&self) -> f32 {
        self.placed.last().map_or(0., |last| last.left + last.width)
    }

    fn at(&self, x: f32) -> Option<&Placed> {
        self.placed.iter().find(|placed| (placed.left..=placed.left + placed.width).contains(&x))
    }
}

/// How the lenses look, and those in view.
#[derive(Clone)]
pub(super) struct ShownLenses {
    pub rows: Vec<LensRow>,
    font: gpui::Font,
    size: Pixels,
    metrics: FontMetrics,
    family: SharedString,
    color: Hsla,
    hovered_color: Hsla,
    selected_color: Hsla,
    hovered: Option<usize>,
}

impl ShownLenses {
    /// Draws a row whose top is `top`, with the text's left at `x`.
    pub fn paint(&self, row: &LensRow, x: f32, top: f32, ascent: i32, is_selected: bool, window: &mut Window, cx: &mut App) {
        for placed in &row.placed {
            let is_hovered = self.hovered == Some(placed.lens);
            let color = match (is_selected, is_hovered) {
                (true, _) => self.selected_color,
                (_, true) => self.hovered_color,
                _ => self.color,
            };
            let run = TextRun {
                len: placed.text.len(),
                font: self.font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(placed.text.clone(), self.size, &[run], None);
            let (left, baseline) = (x + placed.left, top as i32 + ascent);
            let origin = point(px(left), self.metrics.top_for_baseline(baseline));
            shaped.paint(origin, self.metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            if is_hovered {
                let scale = window.scale_factor();
                let (offset, thickness) =
                    FontMetrics::underline(&self.family, self.size, gpui::FontWeight::NORMAL, UNDERLINE_HEIGHT, scale);
                let line = Bounds::new(point(px(left), px(baseline as f32 + 1. + offset)), size(px(placed.width), px(thickness)));
                window.paint_quad(fill(line, color));
            }
        }
    }
}

impl Editor {
    pub fn set_code_lens_provider(&mut self, provider: Option<Rc<dyn CodeLensProvider>>) {
        self.code_lenses = CodeLenses { provider, ..CodeLenses::default() };
        self.layout.forget();
    }

    /// Asks again though the text is the same.
    pub fn refresh_code_lenses(&mut self, cx: &mut Context<Self>) {
        (self.code_lenses.asked, self.code_lenses.failures) = (None, 0);
        cx.notify();
    }

    /// For the debug port: each lens's place, text and row. With `shown`, shows those instead.
    pub fn debug_code_lenses(&mut self, shown: &str, cx: &mut Context<Self>) -> String {
        if !shown.is_empty() {
            let parse = |lens: &str| {
                let mut fields = lens.splitn(3, ' ');
                let mut next = || fields.next().unwrap_or_default();
                let range = next().parse().ok()?..next().parse().ok()?;
                Some(CodeLens { range, text: next().to_owned().into(), id: usize::MAX })
            };
            self.show_code_lenses(shown.split(';').filter_map(parse).collect(), cx);
        }
        let view = self.projection(cx);
        let row = |lens: &CodeLens| view.as_ref().and_then(|view| view.row_above(lens.range.start));
        let lenses = self.code_lenses.lenses.iter().map(|lens| format!("{:?} {:?} row={:?}", lens.range, lens.text, row(lens)));
        lenses.collect::<Vec<_>>().join(", ")
    }

    pub(super) fn has_lens_rows(&self) -> bool {
        !self.code_lenses.lenses.is_empty()
    }

    /// The places whose lines have a row above.
    pub(super) fn lens_places(&self) -> Vec<usize> {
        self.code_lenses.lenses.iter().map(|lens| lens.range.start).collect()
    }

    pub(super) fn take_code_lenses(&mut self, source: &Self) {
        if self.kind == EditorKind::MainEditor {
            self.code_lenses.lenses = source.code_lenses.lenses.clone();
            self.code_lenses.hovered = None;
        }
    }

    /// Moves the lenses with a change of the text.
    pub(super) fn move_code_lenses(&mut self, start: usize, end: usize, inserted: usize) {
        if !self.code_lenses.lenses.is_empty() {
            follow(Rc::make_mut(&mut self.code_lenses.lenses), start, end, inserted);
            self.code_lenses.hovered = None;
        }
    }

    /// `CodeVisionThemeInfoProvider.font`.
    fn lens_font(&self, cx: &App) -> (gpui::Font, Pixels) {
        let size = (f32::from(self.font_size(cx)) - 1.).max(1.);
        (jolt_ui::fonts::ui_font(&cx.theme().ui_font_family), px(size))
    }

    /// The lenses in view.
    pub(super) fn shown_lenses(&self, cx: &App) -> Option<ShownLenses> {
        let view = self.projection(cx).filter(|_| self.has_lens_rows())?;
        let (font, size) = self.lens_font(cx);
        let metrics = self.metrics(cx);
        let line_height = metrics.line_height_px();
        let first = (self.scroll.y / line_height).floor().max(0.) as usize;
        let last = ((self.scroll.y + self.painted.get().0.size.height) / line_height).ceil() as usize;
        let last = last.min(view.doc.line_count() - 1);
        // The line under the last row may be in view only by its lenses.
        let shown = view.source_range(
            view.doc.char_index(first.min(last), 0)
                ..view
                    .doc
                    .char_index((last + 1).min(view.doc.line_count() - 1), view.doc.line_len((last + 1).min(view.doc.line_count() - 1))),
        );
        let first_line = self.document.position_of(shown.start).0;
        let lines = first_line..self.document.position_of(shown.end).0 + 1;
        let shown =
            self.document.char_index(lines.start, 0)..=self.document.char_index(lines.end - 1, self.document.line_len(lines.end - 1));

        let mut rows: Vec<LensRow> = Vec::new();
        let mut line_of_last = None;
        let mut left = 0.;
        for (number, lens) in self.code_lenses.lenses.iter().enumerate().filter(|(_, lens)| shown.contains(&lens.range.start)) {
            let line = self.document.position_of(lens.range.start).0;
            if line_of_last != Some(line) {
                let Some(row) = view.row_above(lens.range.start) else { continue };
                // Of the lines that something folded joins, the first one's.
                if rows.last().is_some_and(|last| last.row == row) {
                    continue;
                }
                line_of_last = Some(line);
                rows.push(LensRow { row, placed: Vec::new() });
                // `painterPosition`: at the end of the line's indentation.
                let text = self.document.line(line);
                let indent = &text[..text.len() - text.trim_start_matches([' ', '\t']).len()];
                left = (crate::line_actions::visual_column(indent) as f32 * metrics.space_width).trunc();
            }
            let Some(row) = rows.last_mut().filter(|row| row.placed.len() < MOST_IN_ROW) else { continue };
            let width = f32::from(java_string_width(&lens.text, &font, size, cx));
            row.placed.push(Placed { lens: number, left, width, text: lens.text.clone() });
            // `DelimiterPainter`.
            left += width + f32::from(size).trunc();
        }
        let theme = cx.theme();
        let attribute = |key: &str| theme.scheme_attributes(key).and_then(|attributes| attributes.foreground).map(hsla);
        let text = jolt_ui::current_theme::editor::foreground(theme);
        Some(ShownLenses {
            rows,
            metrics: FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx),
            family: theme.ui_font_family.clone(),
            font,
            size,
            color: attribute("INLAY_TEXT_WITHOUT_BACKGROUND").unwrap_or(text),
            hovered_color: theme.color_or("Link.activeForeground", 0x548AF7),
            selected_color: theme.scheme_color("SELECTION_FOREGROUND").unwrap_or(text),
            hovered: self.code_lenses.hovered,
        })
    }

    /// The row of lenses at a point in the window, and the one there.
    fn lens_under(&self, at: Point<Pixels>, cx: &App) -> Option<(LensRow, Option<Placed>)> {
        let (bounds, _) = self.painted.get();
        let left = self.text_left(bounds, &self.gutter(cx), cx);
        if !self.has_lens_rows() || !bounds.contains(&at) || at.x < left {
            return None;
        }
        let row = ((at.y - bounds.origin.y + self.scroll.y) / self.metrics(cx).line_height_px()).floor() as usize;
        let row = self.shown_lenses(cx)?.rows.into_iter().find(|shown| shown.row == row)?;
        let placed = row.at(f32::from(at.x - left + self.scroll.x)).cloned();
        Some((row, placed))
    }

    /// Whether a point in the window is in a row above a line, which is no text.
    pub(super) fn is_over_lens_row(&self, at: Point<Pixels>, cx: &App) -> bool {
        self.lens_under(at, cx).is_some()
    }

    pub(super) fn is_over_lens(&self) -> bool {
        self.code_lenses.hovered.is_some()
    }

    pub(super) fn update_hovered_lens(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hovered = at.and_then(|at| self.lens_under(at, cx)?.1).map(|placed| placed.lens);
        if self.code_lenses.hovered != hovered {
            self.code_lenses.hovered = hovered;
            cx.notify();
        }
    }

    /// `mousePressed`: whether a lens takes the press, so that nothing else does.
    pub(super) fn press_lens(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        self.update_hovered_lens(Some(event.position), cx);
        self.is_over_lens() && !event.modifiers.shift && event.button != MouseButton::Middle
    }

    /// `hasBlockInlay`: a press from the text's left to the end of a row of lenses leaves the caret alone.
    pub(super) fn is_press_on_lenses(&self, at: Point<Pixels>, cx: &App) -> bool {
        let left = self.text_left(self.painted.get().0, &self.gutter(cx), cx) - self.scroll.x;
        self.lens_under(at, cx).is_some_and(|(row, _)| f32::from(at.x - left) < row.right())
    }

    /// `mouseReleased`: runs what is under the mouse, wherever it was pressed, or shows its menu.
    pub(super) fn release_lens(&mut self, event: &gpui::MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        // An end of dragging isn't one of a click.
        if event.modifiers.shift || self.drag.is_some() || self.kept.is_some() {
            return;
        }
        let Some((row, Some(placed))) = self.lens_under(event.position, cx) else { return };
        if event.button == MouseButton::Right {
            return self.show_lens_menu(&row, &placed, window, cx);
        }
        let Some(provider) = self.code_lenses.provider.clone() else { return };
        let (id, editor) = (self.code_lenses.lenses[placed.lens].id, cx.entity());
        window.defer(cx, move |window, cx| provider.run(id, editor, window, cx));
    }

    /// `showContextPopup`.
    fn show_lens_menu(&mut self, row: &LensRow, placed: &Placed, window: &mut Window, cx: &mut Context<Self>) {
        let item = |id: &'static str, text: &'static str| ListEntry::Item(ListItem::new(id, text));
        let entries = vec![
            item(HIDE_PROVIDER, "Hide `Code Vision: LSP Code Lens` Inlay Hints"),
            item(HIDE_ALL, "Hide All `Code Vision` Inlay Hints"),
            item(CONFIGURE, "Configure\u{2026}"),
        ];
        let (bounds, _) = self.painted.get();
        let line_height = self.metrics(cx).line_height_px();
        let left = self.text_left(bounds, &self.gutter(cx), cx) - self.scroll.x + px(placed.left);
        // `Disposition.MOUSE_POPUP_DISPOSITION`: over the row, the popup's left at the lens's.
        let at = point(left, bounds.origin.y + line_height * row.row as f32 - self.scroll.y);
        let style = ListStyle { rises: true, speed_search: true, ..ListStyle::default() };
        let on_choose = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            HIDE_PROVIDER => cx.emit(EditorEvent::HideCodeLenses { all: false }),
            HIDE_ALL => cx.emit(EditorEvent::HideCodeLenses { all: true }),
            _ => cx.emit(EditorEvent::OpenSettings("inlay.hints")),
        };
        ContextMenu::show_list_styled(self, |this| &mut this.code_lenses.menu, entries, at, style, on_choose, window, cx);
    }

    pub(super) fn render_lens_menu(&self, window: &mut Window) -> Option<impl IntoElement + use<>> {
        self.code_lenses.menu.render(window)
    }

    /// `EditorCodeVisionContext.resubmitThings`: the caret's row stays where it is in the view, or the middle one if the
    /// caret is out of it.
    fn show_code_lenses(&mut self, mut lenses: Vec<CodeLens>, cx: &mut Context<Self>) {
        let length = self.document.len_chars();
        lenses.retain(|lens| lens.range.start <= lens.range.end && lens.range.end <= length);
        lenses.sort_by_key(|lens| self.document.position_of(lens.range.start).0);
        let place = |lens: &CodeLens| (lens.range.clone(), lens.text.clone());
        let is_same = lenses.iter().map(place).eq(self.code_lenses.lenses.iter().map(place));
        if is_same {
            self.code_lenses.lenses = Rc::new(lenses);
            return;
        }
        self.scroll_at_once();
        let line_height = self.metrics(cx).line_height_px();
        let height = self.painted.get().0.size.height;
        let top = |this: &Self, place: Position, cx: &App| {
            let row = if place == this.caret {
                this.shown_caret(this.projection(cx).as_deref())
            } else {
                this.projection(cx).map_or(place, |view| view.visual(place))
            };
            line_height * row.line as f32 - this.scroll.y
        };
        let mut kept = self.caret;
        let caret_top = top(self, kept, cx);
        if height > px(0.) && (caret_top < px(0.) || caret_top > height) {
            let view = self.projection(cx);
            let last = view.as_ref().map_or(&self.document, |view| &view.doc).line_count() - 1;
            let row = (((self.scroll.y + height / 2.) / line_height).floor().max(0.) as usize).min(last);
            let middle = Position { line: row, column: 0 };
            kept = view.map_or(middle, |view| view.logical(middle));
        }
        let before = top(self, kept, cx);
        self.code_lenses.lenses = Rc::new(lenses);
        self.code_lenses.hovered = None;
        self.beside_wrap = None;
        self.layout.forget();
        self.scroll.y += top(self, kept, cx) - before;
        self.clamp_scroll(cx);
        cx.notify();
    }

    /// Asks about the text shown, if it isn't the one asked about before.
    pub(super) fn watch_code_lenses(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.code_lenses.provider.clone() else { return };
        if !crate::GeneralSettings::get(cx).shows_code_lenses() {
            (self.code_lenses.asked, self.code_lenses.request) = (None, None);
            if self.has_lens_rows() {
                self.show_code_lenses(Vec::new(), cx);
            }
            return;
        }
        if self.code_lenses.asked.as_ref().is_some_and(|text| text.is_instance(self.document.rope())) {
            return;
        }
        let delay = match self.code_lenses.asked {
            _ if self.code_lenses.failures > 0 => RETRY_DELAY,
            Some(_) => DELAY,
            None => Duration::ZERO,
        };
        let text = self.document.rope().clone();
        self.code_lenses.asked = Some(text.clone());
        self.code_lenses.request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(Some(asked)) = this.update(cx, |_, cx| provider.lenses(cx)) else { return };
            let lenses = asked.await;
            this.update(cx, |this, cx| {
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                match lenses {
                    Some(lenses) => {
                        this.code_lenses.failures = 0;
                        this.show_code_lenses(lenses, cx);
                    }
                    None if this.code_lenses.failures < RETRIES => {
                        this.code_lenses.failures += 1;
                        this.code_lenses.asked = None;
                        cx.notify();
                    }
                    None => {}
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenses_follow_the_text() {
        let after = |start, end, inserted| {
            let mut lenses = vec![CodeLens { range: 4..8, text: "".into(), id: 0 }];
            follow(&mut lenses, start, end, inserted);
            lenses.pop().map(|lens| lens.range)
        };
        assert_eq!(after(0, 0, 3), Some(7..11));
        assert_eq!(after(4, 4, 3), Some(7..11));
        assert_eq!(after(5, 6, 0), Some(4..7));
        assert_eq!(after(8, 8, 3), Some(4..8));
        assert_eq!(after(9, 10, 3), Some(4..8));
        assert_eq!(after(6, 10, 1), Some(4..6));
        assert_eq!(after(2, 6, 0), Some(2..4));
        assert_eq!(after(4, 8, 5), None);
        assert_eq!(after(0, 20, 0), None);
    }
}
