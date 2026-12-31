// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java (moveCaretRelatively, doMoveToVisualPosition)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorSettingsState.kt (myIsVirtualSpace, myIsCaretInsideTabs)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorCoordinateMapper.java (xyToVisualPosition)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/TabFragment.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorSizeManager.java (getPreferredSize)
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/BackspaceAction.java
// - platform/code-style-api/src/com/intellij/openapi/editor/EditorModificationUtilEx.java (calcStringToFillVirtualSpace)

//! The caret's moves by columns and rows, and its places that aren't between two characters: past its line's end (the virtual
//! space) and inside a tab.

use super::carets::Change;
use super::*;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::Code;

/// Where a caret may be but between two characters.
#[derive(Clone, Copy, Default)]
pub(super) struct Freedom {
    /// `isVirtualSpace`.
    pub past_end: bool,
    /// `isCaretInsideTabs`.
    pub inside_tabs: bool,
    /// Only on the character under a point, not after it: so a block caret covers what was clicked (`EditorImpl.getTargetPosition`).
    pub on_character: bool,
}

/// A place for a caret.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Spot {
    /// Its column may be past the line's end.
    pub place: Position,
    /// How many of the hints there are before it.
    pub past_hints: usize,
    /// How many columns it is into the tab there.
    pub in_tab: usize,
}

/// `myDesiredX`: what the caret keeps to in moves up and down.
#[derive(Clone, Copy, Debug)]
pub(super) enum DesiredX {
    /// From the text's left.
    At(Pixels),
    /// Where this place is: that of the caret that this one was cloned from.
    Of(Position),
}

impl Spot {
    /// The place under `x` in a line, from the line's start.
    fn under(
        (document, line): (&Document, usize),
        (display, shaped): (&DisplayLine, &LaidOut),
        x: Pixels,
        freedom: Freedom,
        metrics: &EditorMetrics,
    ) -> Self {
        let end = document.line_len(line);
        let (column, past_hints) = display.column_for_x(x, shaped);
        let column = column.min(end);
        let mut spot = Self { place: Position { line, column }, past_hints, in_tab: 0 };
        // `TabFragment.xToVisualColumn`: to the nearer side, or a column between.
        let tab = [Some(column), column.checked_sub(1)].into_iter().flatten().find_map(|column| {
            let (left, right) = (display.x_past_hints(column, shaped, metrics), display.x_for_column(column + 1, shaped, metrics));
            (document.char_at(line, column) == Some('\t') && left < x && x < right).then_some((column, left, right))
        });
        if let Some((tab, left, right)) = tab {
            let into = ((x - left) / px(metrics.space_width)).round() as usize;
            let width = document.visual_column(line, tab + 1) - document.visual_column(line, tab);
            let is_past = if freedom.inside_tabs { into >= width } else { x > (left + right) / 2. };
            spot = match is_past {
                true => Self { place: Position { line, column: tab + 1 }, past_hints: 0, in_tab: 0 },
                false => Self {
                    place: Position { line, column: tab },
                    past_hints: display.gaps_at(tab),
                    in_tab: if freedom.inside_tabs { into } else { 0 },
                },
            };
        }
        if freedom.past_end && spot.place.column == end {
            let past = (x - display.x_past_hints(end, shaped, metrics)) / px(metrics.space_width);
            spot.place.column += past.round().max(0.) as usize;
        }
        // `VisualPosition.leansRight`: else the point is in the half before the place.
        let hints: f32 = display.gaps.iter().filter(|gap| gap.column == spot.place.column).take(spot.past_hints).map(|gap| gap.width).sum();
        let place_x = display.x_for_column(spot.place.column, shaped, metrics) + px(hints + spot.in_tab as f32 * metrics.space_width);
        if freedom.on_character && x <= place_x {
            spot = spot.a_column_back((document, line), display, freedom);
        }
        spot
    }

    fn a_column_back(self, (document, line): (&Document, usize), display: &DisplayLine, freedom: Freedom) -> Self {
        if self.in_tab > 0 {
            return Self { in_tab: self.in_tab - 1, ..self };
        }
        if self.past_hints > 0 {
            return Self { past_hints: self.past_hints - 1, ..self };
        }
        let Some(column) = self.place.column.checked_sub(1) else { return self };
        let is_tab = freedom.inside_tabs && document.char_at(line, column) == Some('\t');
        let in_tab = if is_tab { document.visual_column(line, column + 1) - document.visual_column(line, column) - 1 } else { 0 };
        Self { place: Position { column, ..self.place }, past_hints: display.gaps_at(column), in_tab }
    }
}

impl Editor {
    /// Whether the caret may be past a line's end. Column mode needs it; text fields and template editors never have it
    /// (`setVirtualSpace(false)`).
    pub(super) fn has_virtual_space(&self, cx: &App) -> bool {
        self.freedom(cx).past_end
    }

    pub(super) fn freedom(&self, cx: &App) -> Freedom {
        if self.column_mode {
            return Freedom { past_end: true, ..Freedom::default() };
        }
        if self.one_line || self.embedded.is_some() || self.document.is_template() {
            return Freedom::default();
        }
        let settings = crate::GeneralSettings::get(cx);
        Freedom { past_end: settings.virtual_space, inside_tabs: settings.caret_inside_tabs, on_character: false }
    }

    /// The place in the text for a caret at `at` (`Caret.getOffset`).
    pub(super) fn in_text(&self, at: Position) -> Position {
        if at.line < self.document.line_count() { Position { column: at.column.min(self.document.line_len(at.line)), ..at } } else { at }
    }

    /// Selections are of text: only the caret itself may be past a line's end, but in column mode.
    pub(super) fn select_text(&self, own: CaretState) -> CaretState {
        if self.column_mode {
            return own;
        }
        let (lead, end) = (self.in_text(own.lead), self.in_text(own.end));
        if lead == end { CaretState::at(own.caret) } else { CaretState { lead, end, ..own } }
    }

    /// How far into a tab the caret is.
    pub(super) fn in_tab(&self) -> usize {
        self.in_tab.filter(|(caret, _)| *caret == self.caret).map_or(0, |(_, columns)| columns)
    }

    pub(super) fn set_in_tab(&mut self, columns: usize) {
        self.in_tab = (columns > 0).then_some((self.caret, columns));
    }

    /// Puts the caret beside the hints and into the tab at its place as in `spot`.
    pub(super) fn put_beside(&mut self, spot: Spot) {
        if self.caret == spot.place {
            self.set_past_hints(spot.past_hints);
            self.set_in_tab(spot.in_tab);
        }
    }

    /// The columns of the tab at a place, 0 if there is none.
    fn tab_width(&self, at: Position, cx: &App) -> usize {
        let view = self.projection(cx);
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let Position { line, column } = view.as_ref().map_or(at, |view| view.visual(at));
        if document.char_at(line, column) != Some('\t') {
            return 0;
        }
        document.visual_column(line, column + 1) - document.visual_column(line, column)
    }

    /// Whether the caret is as wide as a character (`EditorUtil.isBlockLikeCaret`).
    pub(super) fn has_block_caret(&self, cx: &App) -> bool {
        self.overwriting != (EditorSettings::get(cx).block_caret && self.embedded.is_none())
    }

    /// The place under `x`, from the text's left, in a row shown.
    pub(super) fn spot_in_row(&self, row: usize, x: Pixels, window: &Window, cx: &App) -> Spot {
        self.free_spot_in_row(row, x, self.freedom_in_row(row, cx), window, cx)
    }

    /// A wrapped row has no space past its end.
    pub(super) fn freedom_in_row(&self, row: usize, cx: &App) -> Freedom {
        let wrapped = self.projection(cx).is_some_and(|view| view.row_end(row).1);
        let freedom = self.freedom(cx);
        Freedom { past_end: freedom.past_end && !wrapped, ..freedom }
    }

    pub(super) fn free_spot_in_row(&self, row: usize, x: Pixels, freedom: Freedom, window: &Window, cx: &App) -> Spot {
        let view = self.projection(cx);
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let ((font, size), metrics) = (self.font(cx), self.metrics(cx));
        let (display, shaped) = plain_line(document, row, x.max(px(0.)), &metrics, font, size, self.gaps(row, cx), window);
        Spot::under((document, row), (&display, &shaped), x.max(px(0.)), freedom, &metrics)
    }

    /// `moveCaretRelatively` by a column for a caret that is past its line's end or inside a tab. Whether it moved so.
    pub(super) fn move_aside(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) -> bool {
        let caret = self.caret;
        let end = self.document.line_len(caret.line);
        if caret.column > end {
            let column = if right { caret.column + 1 } else { caret.column - 1 };
            self.desired_x = None;
            self.set_caret(Position { column, ..caret }, extend, cx);
            if column == end {
                self.go_past_hints();
            }
            return true;
        }
        let columns = self.in_tab();
        if columns == 0 || right && columns + 1 >= self.tab_width(caret, cx) {
            return false;
        }
        self.put_in_tab(caret, if right { columns + 1 } else { columns - 1 }, extend, cx);
        true
    }

    /// The same for a caret that goes there.
    pub(super) fn step_aside(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) -> bool {
        let (freedom, caret) = (self.freedom(cx), self.caret);
        if right && freedom.past_end && caret.column == self.document.line_len(caret.line) {
            self.desired_x = None;
            self.set_caret(Position { column: caret.column + 1, ..caret }, extend, cx);
            return true;
        }
        if !freedom.inside_tabs || self.column_mode {
            return false;
        }
        let tab = match right {
            true => (self.in_tab() == 0).then_some(caret),
            false => caret.column.checked_sub(1).map(|column| Position { column, ..caret }),
        };
        let Some((tab, width)) = tab.map(|tab| (tab, self.tab_width(tab, cx))).filter(|(_, width)| *width > 1) else { return false };
        self.put_in_tab(tab, if right { 1 } else { width - 1 }, extend, cx);
        true
    }

    fn put_in_tab(&mut self, tab: Position, columns: usize, extend: bool, cx: &mut Context<Self>) {
        self.desired_x = None;
        self.set_caret(tab, extend, cx);
        self.go_past_hints();
        self.set_in_tab(columns);
    }

    /// Where a caret is, from the text's left (`getCurrentX`, in whole pixels).
    fn caret_x(&self, shown: Position, past_hints: usize, in_tab: usize, window: &Window, cx: &App) -> Pixels {
        let left = self.text_left(self.painted.get(), &self.gutter(cx), cx) - self.scroll.x;
        let gaps = self.gaps(shown.line, cx).hints.into_iter().filter(|gap| gap.column == shown.column);
        let hints: f32 = gaps.take(past_hints).map(|gap| gap.width).sum();
        let aside = hints + in_tab as f32 * self.metrics(cx).space_width;
        px(f32::from(self.x_of(shown, window, cx) - left + px(aside)).trunc())
    }

    /// `moveCaretRelatively` by rows: the caret keeps to one x rather than to one column.
    pub(super) fn move_by_rows(&mut self, action: &str, page: usize, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let (paged, up) = (action.contains("Page"), action.ends_with("Up"));
        let distance = if paged { page } else { 1 };
        if self.column_mode {
            if paged {
                self.scroll_page(!up, cx);
            }
            let line = if up { self.caret.line.saturating_sub(distance) } else { self.caret.line + distance };
            let line = line.min(self.document.line_count() - 1);
            let column = crate::column::logical(&self.document, self.caret);
            self.desired_x = None;
            return self.set_caret(crate::column::position(&self.document, line, column), extend, cx);
        }
        let view = self.projection(cx);
        let shown = self.shown_caret(view.as_deref());
        let x = match self.desired_x {
            Some(DesiredX::At(x)) => x,
            Some(DesiredX::Of(place)) => {
                let shown = view.as_ref().map_or(place, |view| view.visual(place));
                self.caret_x(shown, 0, 0, window, cx)
            }
            None => self.caret_x(shown, self.past_hints(), self.in_tab(), window, cx),
        };
        if paged {
            self.scroll_page(!up, cx);
        }
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let last = document.line_count() - 1;
        let target = match &view {
            Some(view) => view.row_from(shown.line, up, paged.then_some(page)),
            None if up => shown.line.checked_sub(distance),
            None => Some(shown.line + distance).filter(|row| *row <= last),
        };
        let to = match target {
            Some(row) => self.spot_in_row(row, x, window, cx),
            // Past the first line to its start, and past the last to its end, or further.
            None if up => Spot::default(),
            None => {
                let end = document.line_len(last);
                let columns = (x / px(self.metrics(cx).space_width)).round() as usize;
                let past = columns.saturating_sub(document.visual_column(last, end));
                let column = if self.has_virtual_space(cx) { end + past } else { end };
                Spot { place: Position { line: last, column }, past_hints: usize::MAX, in_tab: 0 }
            }
        };
        match &view {
            Some(view) => self.set_shown_caret(view, to.place, extend, cx),
            None => self.set_caret(to.place, extend, cx),
        }
        self.set_past_hints(to.past_hints.min(self.hints_at_caret()));
        self.set_in_tab(to.in_tab);
        self.desired_x = Some(DesiredX::At(x));
    }

    /// Notes how far right the carets are that are past their lines' ends, which the view can be scrolled to.
    pub(super) fn note_far_carets(&self, window: &Window, cx: &App) {
        let is_far = |at: &Position| at.line < self.document.line_count() && at.column > self.document.line_len(at.line);
        let view = self.projection(cx);
        let carets = self.secondary.iter().map(|caret| caret.1).chain([self.caret]).filter(is_far);
        let x = carets.map(|at| self.caret_x(view.as_ref().map_or(at, |view| view.visual(at)), 0, 0, window, cx));
        self.far_caret.set(x.fold(px(0.), Pixels::max));
    }

    /// `calcStringToFillVirtualSpace`: what goes before a text put at a place past its line's end.
    pub(super) fn filler(&self, at: Position, cx: &App) -> String {
        let end = self.document.line_len(at.line);
        let mut missing = at.column.saturating_sub(end);
        let mut filler = String::new();
        if missing > 0 && end == 0 {
            let offset = self.document.char_index(at.line, 0);
            self.document.parse(Some(highlighting::PARSE_BUDGET));
            let indent = Code::new(&self.document, offset..offset, SmartKeysSettings::get(cx)).line_end(offset).map(|edit| edit.text);
            let tab = self.document.tab_size();
            if let Some(indent) = indent {
                // As much of the line's indentation as there is room for.
                for blank in indent.chars() {
                    let width = if blank == '\t' { tab } else { 1 };
                    if missing < width {
                        break;
                    }
                    missing -= width;
                    filler.push(blank);
                }
            } else if offset < self.document.len_chars() && self.document.tab_text(0) == "\t" {
                filler.extend(std::iter::repeat_n('\t', missing / tab));
                missing %= tab;
            }
        }
        filler.extend(std::iter::repeat_n(' ', missing));
        filler
    }

    /// `fillVirtualSpaceUntilCaret` at every caret with nothing selected. Whether there was something to fill.
    pub(super) fn fill_virtual_space(&mut self, typing: bool, cx: &mut Context<Self>) -> bool {
        if self.block().is_some() {
            return false;
        }
        let mut carets = self.carets();
        if !carets.iter().any(|own| self.is_far(*own)) {
            return false;
        }
        carets.sort_by_key(|own| own.selection().0);
        let changes = carets.into_iter().map(|own| {
            let (start, end) = own.selection();
            let (start, end, caret) = (self.char_index(start), self.char_index(end), self.char_index(own.caret));
            let text = if own.selects() { String::new() } else { self.filler(own.caret, cx) };
            let selects = own.selects().then_some((0, (end - start) as isize));
            let caret = if own.selects() { caret - start } else { text.chars().count() };
            Change { range: start..start, text, caret: Some(caret), selects }
        });
        let changes = changes.collect();
        self.replace_at_carets(changes, typing, cx)
    }

    /// Whether the caret is past its line's end with nothing selected.
    fn is_far(&self, own: CaretState) -> bool {
        !own.selects() && own.caret.column > self.document.line_len(own.caret.line)
    }

    /// How far each caret is past its line's end, in the text's order.
    pub(super) fn columns_past_ends(&self) -> Vec<usize> {
        let mut carets = self.carets();
        carets.sort_by_key(|own| own.caret);
        carets.iter().map(|own| own.caret.column.saturating_sub(self.document.line_len(own.caret.line))).collect()
    }

    /// Puts carets back that far past the ends they are at: only a change at a caret's own place brings it to the text.
    pub(super) fn put_past_ends(&mut self, columns: &[usize], cx: &mut Context<Self>) {
        let mut carets: Vec<_> = self.carets().into_iter().enumerate().collect();
        if carets.len() != columns.len() || columns.iter().all(|columns| *columns == 0) {
            return;
        }
        let primary = carets.len() - 1;
        carets.sort_by_key(|(_, own)| own.caret);
        for ((_, own), columns) in carets.iter_mut().zip(columns) {
            if own.caret.column == self.document.line_len(own.caret.line) {
                own.caret.column += columns;
            }
        }
        carets.sort_by_key(|(i, _)| *i);
        self.put_carets(carets.into_iter().map(|(_, own)| own).collect(), primary);
        self.move_caret(self.caret, cx);
    }

    /// Goes on in its line to a column shown, where the caret may be there (`moveToVisualPosition`).
    pub(super) fn put_in_column(&mut self, column: usize, cx: &mut Context<Self>) {
        let (freedom, caret) = (self.freedom(cx), self.caret);
        let end = self.document.line_len(caret.line);
        let is_tab = self.document.char_at(caret.line, caret.column) == Some('\t');
        let aside = column.saturating_sub(crate::column::logical(&self.document, caret));
        if freedom.past_end && caret.column == end && aside > 0 {
            self.set_caret(Position { column: end + aside, ..caret }, false, cx);
        } else if freedom.inside_tabs && is_tab && aside < self.tab_width(caret, cx) {
            self.set_in_tab(aside);
        }
    }

    /// Backspace and Delete for carets past their lines' ends: the first only goes back a column. Whether that was all.
    pub(super) fn delete_past_end(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        if self.block().is_some() || !matches!(action, "EditorBackSpace" | "EditorDelete" | "$Delete") {
            return false;
        }
        let carets = self.carets();
        if !carets.iter().any(|own| self.is_far(*own)) {
            return false;
        }
        if action == "EditorBackSpace" && carets.iter().all(|own| self.is_far(*own)) {
            self.desired_x = None;
            let back = |own: CaretState| CaretState::at(Position { column: own.caret.column - 1, ..own.caret });
            let primary = carets.len() - 1;
            self.put_carets(carets.into_iter().map(back).collect(), primary);
            self.move_caret(self.caret, cx);
            if self.caret.column == self.document.line_len(self.caret.line) {
                self.go_past_hints();
            }
        } else {
            self.many_edit(action, "", cx);
        }
        true
    }

    /// `EndHandler` on an empty line: where the caret may be past its end it goes to the indentation without adding it.
    pub(super) fn end_at_indent(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.has_virtual_space(cx) || !self.secondary.is_empty() || self.block().is_some() {
            return false;
        }
        let line = self.caret.line;
        let start = self.document.char_index(line, 0);
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let code = Code::new(&self.document, start..start, SmartKeysSettings::get(cx));
        let Some(indent) = code.line_end(start).map(|edit| edit.text).filter(|indent| !indent.is_empty()) else { return false };
        let columns = indent.chars().map(|blank| if blank == '\t' { self.document.tab_size() } else { 1 }).sum();
        self.desired_x = None;
        self.set_caret(crate::column::position(&self.document, line, columns), false, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: &str = "EditorLeft";
    const RIGHT: &str = "EditorRight";
    const DOWN: &str = "EditorDown";
    const CLONE: &str = "EditorCloneCaretBelow";

    /// The text after keys and actions at the bar in it, and where the carets are shown. All as the reference has them.
    fn after(free: bool, text: &str, actions: &[&str], keys: &str, cx: &mut gpui::TestAppContext) -> (String, String) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(crate::GeneralSettings { virtual_space: free, caret_inside_tabs: free, ..Default::default() });
        });
        let at = text.find('|').expect("a caret");
        let document = Arc::new(Document::from_text(&text.replacen('|', "", 1)));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            editor.move_caret(editor.position_of(text[..at].chars().count()), cx);
            editor.perform_all(&actions.iter().map(|id| id.to_string()).collect::<Vec<_>>(), window, cx);
            if !keys.is_empty() {
                editor.type_keys(keys, window, cx);
            }
            let shown = editor.shown_carets(cx);
            (editor.document.contents(), shown.split(" of").next().unwrap_or_default().to_owned())
        };
        window.update(cx, update).unwrap()
    }

    /// End gives every blank line with a caret its indentation.
    #[gpui::test]
    fn the_end_of_blank_lines(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let mut document = Document::from_text("class A {\n    void f() {\n\n         \n        int a;\n    }\n}");
        document.set_language(jolt_util::machine_path::MachinePath::new("A.java"));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(document), window, cx));
        let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            let before = editor.document.contents();
            editor.set_caret(Position { line: 2, column: 0 }, false, cx);
            editor.perform_all(&[CLONE, CLONE, "EditorLineEnd"].map(str::to_owned), window, cx);
            assert_eq!(editor.shown_carets(cx).split(" of").next(), Some("2:8 3:8 4:14"));
            assert_eq!(editor.document.contents(), before.replace("{\n\n", "{\n        \n"));
            editor.undo(cx);
            assert_eq!(editor.document.contents(), before);
            assert_eq!(editor.carets().len(), 3);
        };
        window.update(cx, update).unwrap();
    }

    #[gpui::test]
    fn a_block_caret_covers_the_character_clicked(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(crate::GeneralSettings { virtual_space: true, caret_inside_tabs: true, ..Default::default() });
        });
        let document = Arc::new(Document::from_text("a\tbc"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let clicked = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            let space = editor.metrics(cx).space_width;
            let at = |columns: f32, on_character| {
                let freedom = Freedom { on_character, ..editor.freedom_in_row(0, cx) };
                let spot = editor.free_spot_in_row(0, px(columns * space), freedom, window, cx);
                (spot.place.column, spot.in_tab)
            };
            // In the character's left half, in its right half, and at its start.
            assert_eq!([0.3, 0.7, 0.].map(|x| at(x, true)), [(0, 0); 3]);
            assert_eq!([0.3, 0.7].map(|x| at(x, false)), [(0, 0), (1, 0)]);
            // In a tab, and after the text.
            assert_eq!([1.7, 2.3, 3.9, 4.4].map(|x| at(x, true)), [(1, 0), (1, 1), (1, 2), (2, 0)]);
            assert_eq!([5.9, 6.2, 8.7].map(|x| at(x, true)), [(3, 0), (4, 0), (6, 0)]);
        };
        window.update(cx, clicked).unwrap();
    }

    #[gpui::test]
    fn the_caret_goes_past_the_end_and_into_tabs(cx: &mut gpui::TestAppContext) {
        let mut shown = |text: &str, actions: &[&str]| after(true, text, actions, "", cx).1;
        assert_eq!(shown("ab|cd\nx", &[RIGHT; 9]), "0:11");
        assert_eq!(shown("ab|cd\nx", &[RIGHT, RIGHT, RIGHT, LEFT, LEFT]), "0:3");
        assert_eq!(shown("ab\n|cd", &[LEFT]), "0:2");
        assert_eq!(shown("abcdefgh|\nab", &[DOWN]), "1:8");
        assert_eq!(shown("|\tx", &[RIGHT, RIGHT]), "0:2");
        assert_eq!(shown("|\tx", &[RIGHT; 5]), "0:5");
        assert_eq!(shown("\t|x", &[LEFT]), "0:3");
        assert_eq!(shown("abcdef|\nab\nabcdefgh", &[CLONE, CLONE]), "0:6 1:6 2:6");
        assert_eq!(shown("ab|\nab\nabx", &[RIGHT, RIGHT, CLONE, "EditorBackSpace"]), "0:3 1:3");
        assert_eq!(shown("abcdef|\nab\nabcdefgh", &[CLONE, CLONE, "EditorBackSpace"]), "0:5 1:5 2:5");
        assert_eq!(shown("abcd|\n\tx\ty", &[RIGHT, RIGHT, RIGHT, "EditorDeleteLine"]), "0:7");
        assert_eq!(shown("abcd|\nx", &[RIGHT, "EditorDuplicate"]), "1:4");
        // From where a paragraph ends, not in the column from before.
        assert_eq!(shown("a\n\nab|cd\nabcd\n\nabcd", &[DOWN, "EditorForwardParagraph", "EditorUp"]), "3:0");
        assert_eq!(shown("a\n\nab|cd\nabcd\n\nabcd", &[DOWN, "EditorBackwardParagraph", DOWN]), "2:0");
        assert_eq!(shown("abcd|\nx", &[RIGHT, "EditorToggleCase"]), "0:5");
    }

    #[gpui::test]
    fn what_is_missing_is_filled_with_spaces(cx: &mut gpui::TestAppContext) {
        let mut text = |text: &str, actions: &[&str], keys: &str| after(true, text, actions, keys, cx).0;
        assert_eq!(text("ab|\nx", &[RIGHT; 3], "yz"), "ab   yz\nx");
        assert_eq!(text("a\n|\nb", &[RIGHT; 3], "x"), "a\n   x\nb");
        assert_eq!(text("abcdef|\nab\nabcdefgh", &[CLONE, CLONE], "x"), "abcdefx\nab    x\nabcdefxgh");
        assert_eq!(text("ab|\ncd", &[RIGHT, RIGHT, "EditorDelete"], ""), "ab  cd");
        assert_eq!(text("ab|\n\nx", &[RIGHT, RIGHT, "EditorDelete"], ""), "ab\nx");
        assert_eq!(text("ab|", &[RIGHT, RIGHT, "EditorDelete"], ""), "ab");
        assert_eq!(text("ab|\ncd", &[RIGHT, RIGHT, "EditorBackSpace"], ""), "ab\ncd");
        assert_eq!(text("ab|\ncd", &[RIGHT, RIGHT, "EditorEnter"], ""), "ab\n\ncd");
        assert_eq!(text("ab|\ncd", &[RIGHT, RIGHT, "$Undo"], "x\u{e000}"), "ab x \ncd");
    }

    #[gpui::test]
    fn the_caret_keeps_its_column_when_its_spaces_are_stripped(cx: &mut gpui::TestAppContext) {
        for free in [true, false] {
            cx.update(|cx| {
                jolt_ui::init("Islands Dark", cx).expect("the theme");
                let on_save = crate::settings::OnSaveSettings { keep_spaces_on_caret_line: false, ..Default::default() };
                cx.set_global(crate::GeneralSettings { virtual_space: free, on_save, ..Default::default() });
            });
            let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("\tab\ncd")), window, cx));
            let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                editor.move_caret(Position { line: 0, column: 3 }, cx);
                editor.type_text("  ", window, cx);
                editor.prepare_to_save(true, cx);
                (editor.document.contents(), editor.caret.column)
            };
            assert_eq!(window.update(cx, update).unwrap(), ("\tab\ncd".to_owned(), if free { 5 } else { 3 }));
        }
    }

    #[gpui::test]
    fn without_the_options_the_caret_stays_in_the_text(cx: &mut gpui::TestAppContext) {
        let mut shown = |text: &str, actions: &[&str]| after(false, text, actions, "", cx).1;
        assert_eq!(shown("ab|\ncd", &[RIGHT]), "1:0");
        assert_eq!(shown("|\tx", &[RIGHT]), "0:4");
        assert_eq!(shown("abcdefgh|\nab\nabcdefghi", &[DOWN]), "1:2");
        assert_eq!(shown("abcdefgh|\nab\nabcdefghi", &[DOWN, DOWN]), "2:8");
        // Rows are gone through by x: to the nearer side of a tab.
        assert_eq!(shown("abc|\n\tx\nabcdef", &[DOWN]), "1:4");
        assert_eq!(shown("abc|\n\tx\nabcdef", &[DOWN, DOWN]), "2:3");
        assert_eq!(shown("a|\n\tx", &[DOWN]), "1:0");
        assert_eq!(shown("abcdef|\nab\nabcdefgh", &[CLONE, CLONE]), "0:6 1:2 2:6");
    }
}
