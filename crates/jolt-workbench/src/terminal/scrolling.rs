// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalOutputScrollingModelImpl.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/impl/TerminalEditorFactory.kt (addTopAndBottomInsets)
// - plugins/terminal/src/org/jetbrains/plugins/terminal/block/ui/TerminalUi.kt

//! The scroll position of a terminal. It follows the cursor until the user scrolls up.

use std::rc::Rc;

/// `TerminalUi.blockTopInset` and `blockBottomInset`.
const TOP_INSET: f32 = 6.;
const BOTTOM_INSET: f32 = 6.;

/// The space between two command blocks, with the separator (`createTopInlay` and `createBottomInlay` of `TerminalBlocksDecorator`).
const GAP: f32 = BOTTOM_INSET + SEPARATOR + TOP_INSET;
const SEPARATOR: f32 = 1.;

/// What the position depends on. Rows are indexes from the start of the scrollback.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Content {
    pub rows: usize,
    pub row_height: f32,
    /// Of the visible area.
    pub height: f32,
    /// The first row of the screen, and the number of its line.
    pub screen_top: usize,
    pub top_line: u64,
    /// The last row of the screen that isn't blank.
    pub last_text: usize,
    /// If it is visible.
    pub cursor: Option<usize>,
    /// The alternate screen has no insets and doesn't scroll.
    pub is_alternate: bool,
    /// The first rows of all command blocks except for the first one, which have a gap above.
    pub block_rows: Rc<[usize]>,
    /// The shell reports its commands.
    pub has_blocks: bool,
}

impl Content {
    fn top_inset(&self) -> f32 {
        if self.is_alternate { 0. } else { TOP_INSET }
    }

    /// The top of a row.
    pub fn y(&self, row: usize) -> f32 {
        self.y_after(self.block_rows.partition_point(|start| *start <= row), row)
    }

    fn y_after(&self, gaps: usize, row: usize) -> f32 {
        self.top_inset() + row as f32 * self.row_height + gaps as f32 * GAP
    }

    /// The top of the separator above a block.
    pub fn separator(&self, first_row: usize) -> f32 {
        self.y(first_row) - TOP_INSET - SEPARATOR
    }

    /// The row at `y`, limited to those that exist.
    pub fn row_at(&self, y: f32) -> usize {
        // A gap belongs to the row above.
        let (mut gaps, mut after) = (0, self.block_rows.len());
        while gaps < after {
            let middle = (gaps + after) / 2;
            if self.y_after(middle + 1, self.block_rows[middle]) <= y { gaps = middle + 1 } else { after = middle }
        }
        let row = ((y - self.y_after(gaps, 0)) / self.row_height).max(0.) as usize;
        row.min(self.block_rows.get(gaps).copied().unwrap_or(self.rows).saturating_sub(1))
    }
}

#[derive(Debug)]
pub(super) struct Scrolling {
    pub y: f32,
    /// `shouldScrollToCursor`.
    pub follows: bool,
    /// The line at the top of the screen and the position relative to it, as they were last while following (`ScrollPosition`).
    last: Option<(u64, f32)>,
    /// Empty space below the text, for positions that are further down than the text allows (`TerminalScrollPaddingController`).
    padding: f32,
}

impl Default for Scrolling {
    fn default() -> Self {
        Self { y: 0., follows: true, last: None, padding: 0. }
    }
}

impl Scrolling {
    pub fn content_height(&self, content: &Content) -> f32 {
        if content.is_alternate { content.height } else { content.y(content.rows) + BOTTOM_INSET + self.padding }
    }

    fn largest(&self, content: &Content) -> f32 {
        (self.content_height(content) - content.height).max(0.)
    }

    /// Scrolls to the cursor (`updateScrollPosition`). `last_top` is the row where the line in `last` starts, if it still exists.
    pub fn follow(&mut self, content: &Content, last_top: impl FnOnce(u64) -> Option<usize>) {
        if content.is_alternate {
            self.y = 0.;
            return;
        }
        // `getTopInset`: lines above the screen would show if it started higher, except for the first line. With blocks, there is a gap
        // above the prompt after Ctrl+L.
        let inset = if content.screen_top == 0 || content.has_blocks { TOP_INSET } else { 0. };
        let screen_top = content.y(content.screen_top) - inset;
        let last_row = content.last_text.max(content.cursor.unwrap_or(0));
        let screen_bottom = content.y(last_row + 1) + BOTTOM_INSET;
        self.y = if content.cursor == Some(content.screen_top) {
            // As after `clear`.
            screen_top
        } else {
            // It doesn't scroll up, or the text would jump while lines are added and removed at the end (`lastScrollYFloor`).
            let last = self.last.filter(|(line, _)| content.top_line >= *line);
            let last = last.and_then(|(line, y)| Some(content.y(last_top(line)?) + y)).unwrap_or(0.);
            (screen_bottom - content.height).max(screen_top).max(last)
        };
        self.padding = 0.;
        self.padding = (self.y + content.height - self.content_height(content)).max(0.);
        self.last = Some((content.top_line, self.y - content.y(content.screen_top)));
    }

    /// After the height changed. Unlike in IntelliJ, where `lastScrollYFloor` leaves empty space below the text after the view got
    /// higher.
    pub fn forget_last(&mut self) {
        self.last = None;
    }

    /// Scrolls to `y`, and follows the cursor again at the bottom.
    pub fn scroll_to(&mut self, y: f32, content: &Content) {
        let largest = self.largest(content);
        self.y = y.clamp(0., largest);
        self.follows = self.y >= largest;
    }

    /// `scrollByLines`: the first and the last step include the insets.
    pub fn scroll_by_rows(&mut self, rows: isize, content: &Content) {
        let largest = self.largest(content);
        let last = content.row_at(largest);
        let target = content.row_at(self.y).min(last).saturating_add_signed(rows).min(last);
        let y = if target >= last {
            largest
        } else if target == 0 {
            0.
        } else {
            content.y(target)
        };
        self.scroll_to(y, content);
    }

    /// `scrollByPages`.
    pub fn scroll_by_pages(&mut self, pages: isize, content: &Content) {
        let rows = ((content.height / content.row_height) as isize).max(1);
        self.scroll_by_rows(rows * pages, content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen of ten rows, 5 pixels higher than they are.
    fn content(rows: usize, screen_top: usize, cursor: usize) -> Content {
        let (last_text, cursor) = (rows - 1, Some(cursor));
        let (row_height, height, top_line) = (20., 205., screen_top as u64);
        Content { rows, row_height, height, screen_top, top_line, last_text, cursor, ..Content::default() }
    }

    fn follow(scrolling: &mut Scrolling, content: &Content) -> f32 {
        scrolling.follow(content, |line| Some(line as usize));
        scrolling.y
    }

    #[test]
    fn it_follows_the_cursor() {
        let mut scrolling = Scrolling::default();
        assert_eq!(follow(&mut scrolling, &content(1, 0, 0)), 0.);
        // Ten rows and both insets are 7 pixels higher than the view.
        assert_eq!(follow(&mut scrolling, &content(10, 0, 9)), 7.);
        assert_eq!(follow(&mut scrolling, &content(30, 20, 29)), 407.);
        // A shorter text doesn't scroll up. After `clear`, the cursor is at the top of the screen.
        assert_eq!(follow(&mut scrolling, &content(25, 20, 24)), 407.);
        assert_eq!(scrolling.content_height(&content(25, 20, 24)), 612.);
        assert_eq!(follow(&mut scrolling, &content(26, 25, 25)), 506.);
        assert_eq!(scrolling.padding, 179.);
        // A higher view shows more lines above.
        scrolling.forget_last();
        let higher = Content { height: 405., screen_top: 6, ..content(26, 25, 25) };
        assert_eq!(follow(&mut scrolling, &higher), 127.);
    }

    #[test]
    fn blocks_have_gaps() {
        let block_rows: Rc<[usize]> = [2, 3, 7].into();
        let content = Content { block_rows, has_blocks: true, ..content(30, 20, 29) };
        assert_eq!([0, 1, 2, 3, 7].map(|row| content.y(row)), [6., 26., 59., 92., 185.]);
        assert_eq!(content.separator(2), 52.);
        for row in 0..30 {
            let y = content.y(row);
            assert_eq!((content.row_at(y), content.row_at(y + 19.)), (row, row));
        }
        assert_eq!([0., 50., 58., 85., 900.].map(|y| content.row_at(y)), [0, 1, 1, 2, 29]);
        assert_eq!(follow(&mut Scrolling::default(), &content), 446.);
    }

    #[test]
    fn it_stops_following_while_scrolled_up() {
        let (mut scrolling, content) = (Scrolling::default(), content(30, 20, 29));
        follow(&mut scrolling, &content);
        scrolling.scroll_by_rows(-1, &content);
        assert_eq!((scrolling.y, scrolling.follows), (386., false));
        scrolling.scroll_by_pages(-1, &content);
        assert_eq!(scrolling.y, 186.);
        scrolling.scroll_by_pages(-1, &content);
        assert_eq!(scrolling.y, 0.);
        scrolling.scroll_by_rows(1, &content);
        assert_eq!(scrolling.y, 26.);
        scrolling.scroll_by_pages(5, &content);
        assert_eq!((scrolling.y, scrolling.follows), (407., true));
    }
}
