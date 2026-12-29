// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/consoleView/impl/src/com/intellij/execution/impl/ConsoleViewImpl.kt
// - platform/consoleView/impl/src/com/intellij/execution/impl/ConsoleViewUtil.java
// - platform/consoleView/impl/src/com/intellij/execution/impl/EditorHyperlinkSupport.java
// - platform/platform-impl/src/com/intellij/execution/impl/EditorHyperlinkEffectSupport.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (scrollToTheEnd)
// - platform/vcs-impl/src/com/intellij/vcs/console/VcsConsoleView.kt (updateFoldings)
// - platform/platform-api/src/com/intellij/execution/process/ConsoleHighlighter.java
// - platform/platform-api/src/com/intellij/execution/process/ColoredOutputTypeRegistryImpl.java (getAnsiColor)

//! A console's text: printed at its end in colors, with parts that fold and addresses that a click opens. While the caret is in
//! the last line, or the view at the bottom, it stays at the end.

use std::ops::Range;

use jolt_syntax::{Keys, Span};

use super::*;
use crate::web_links::WebLink;

/// How many characters a console keeps, those printed last (`ConsoleBuffer.getCycleBufferSize`).
const BUFFER_SIZE: usize = 1024 * 1024;

/// The keys of a terminal's colors (`ConsoleHighlighter`), dark ones first; those of ordinary output for ones that a scheme lacks.
/// Only their foregrounds count (`ColoredOutputTypeRegistryImpl.getAnsiColor`).
pub const TERMINAL_COLORS: [Keys; 16] = [
    &["CONSOLE_BLACK_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_RED_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_GREEN_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_YELLOW_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_BLUE_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_MAGENTA_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_CYAN_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_GRAY_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_DARKGRAY_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_RED_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_GREEN_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_YELLOW_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_BLUE_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_MAGENTA_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_CYAN_BRIGHT_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
    &["CONSOLE_WHITE_OUTPUT", "CONSOLE_NORMAL_OUTPUT"],
];

/// What folds in a console's lines, given without their breaks.
#[derive(Clone, Copy)]
pub struct ConsoleFolding {
    /// Characters of a line, and what shows in their place (`VcsConsoleFolding`).
    pub in_line: fn(&str) -> Vec<(Range<usize>, SharedString)>,
    /// Whether a line folds together with those beside it like it, the last of which shows for all (`ConsoleFolding`).
    pub is_folded: fn(&str) -> bool,
}

pub(super) struct Console {
    folding: ConsoleFolding,
    /// Scrolled away from the end with the caret in the last line: the next text doesn't bring the end back (`myCancelStickToEnd`).
    was_scrolled_away: bool,
    /// The address opened last.
    followed: Option<Range<usize>>,
    /// Whether the mouse is over one.
    is_over_link: bool,
    /// Where the button went down.
    pressed_at: Option<Point<Pixels>>,
}

impl Editor {
    pub fn console(folding: ConsoleFolding, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(Arc::new(Document::from_text("")), window, cx);
        editor.console = Some(Console { folding, was_scrolled_away: false, followed: None, is_over_link: false, pressed_at: None });
        editor.set_kind(EditorKind::Console, cx);
        editor.set_viewer(true, cx);
        editor
    }

    /// Prints text at the end, each part with the keys of its color.
    pub fn print(&mut self, parts: &[(String, Keys)], cx: &mut Context<Self>) {
        let text: String = parts.iter().map(|(text, _)| text.as_str()).collect();
        if text.is_empty() {
            return;
        }
        let was_scrolled_away = self.console.as_mut().is_some_and(|console| std::mem::take(&mut console.was_scrolled_away));
        let sticks = !was_scrolled_away && self.sticks_to_end(cx);
        let start = self.document.len_chars();
        // Set aside, so that the last one doesn't grow with what comes after it.
        let colors = self.names();
        self.set_colors(Vec::new(), cx);
        let mut colors = Rc::unwrap_or_clone(colors);
        self.replace_unnoticed(start..start, &text, cx);
        let mut at = start;
        for (text, keys) in parts {
            let end = at + text.chars().count();
            match colors.last_mut() {
                Some(last) if last.range.end == at && last.keys == *keys => last.range.end = end,
                _ if at < end => colors.push(Span::new(at..end, keys)),
                _ => {}
            }
            at = end;
        }
        // The buffer is cyclic: the first characters go.
        let excess = at.saturating_sub(BUFFER_SIZE);
        if excess > 0 {
            self.replace_unnoticed(0..excess, "", cx);
            colors.retain_mut(|color| {
                color.range = color.range.start.saturating_sub(excess)..color.range.end.saturating_sub(excess);
                !color.range.is_empty()
            });
            if let Some(console) = &mut self.console {
                let followed = console.followed.take().filter(|link| link.start >= excess);
                console.followed = followed.map(|link| link.start - excess..link.end - excess);
            }
        }
        self.set_colors(colors, cx);
        self.fold_console_from(self.document.position_of(start.saturating_sub(excess)).0, cx);
        if sticks {
            // What is selected stays so.
            let selecting = Some(self.own_caret()).filter(|own| own.selects());
            self.show_console_end(cx);
            if let Some(own) = selecting {
                self.put_own_caret(own);
            }
        }
        cx.notify();
    }

    /// Changes the text without a step to undo.
    fn replace_unnoticed(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let followed = self.before_edits(&[(range.clone(), text.to_owned())], cx);
        self.apply(range.start, range.end, text, None, cx);
        self.after_edits(followed, cx);
    }

    /// `ConsoleViewImpl.doClear`.
    pub fn clear_console(&mut self, cx: &mut Context<Self>) {
        self.replace_unnoticed(0..self.document.len_chars(), "", cx);
        self.set_colors(Vec::new(), cx);
        if let Some(console) = &mut self.console {
            console.followed = None;
        }
    }

    /// `isStickingToEnd`.
    fn sticks_to_end(&self, cx: &App) -> bool {
        self.caret.line + 1 >= self.document.line_count() || self.scroll.y >= self.max_scroll(cx).y
    }

    /// `updateStickToEndState`: the user scrolled.
    pub(super) fn scrolled_by_hand(&mut self, cx: &App) {
        let is_at_end = self.scroll.y >= self.max_scroll(cx).y;
        let is_in_last_line = self.caret.line + 1 >= self.document.line_count();
        if let Some(console) = self.console.as_mut().filter(|_| !is_at_end && is_in_last_line) {
            console.was_scrolled_away = true;
        }
    }

    /// `ScrollToTheEndToolbarAction`: nothing stays selected, and the view goes to the caret at the end.
    pub fn scroll_to_the_end(&mut self, cx: &mut Context<Self>) {
        self.go_to_the_end(false, cx);
    }

    /// With `prefers_down`, not to an empty last line (`preferVerticalScroll`).
    fn go_to_the_end(&mut self, prefers_down: bool, cx: &mut Context<Self>) {
        let line = self.document.line_count() - 1;
        let was_in_last_line = self.caret.line == line;
        let end = Position { line, column: self.document.line_len(line) };
        self.move_caret_to(end, cx);
        if prefers_down && end.column == 0 {
            self.begin_scroll();
            self.scroll.y = self.max_scroll(cx).y;
        } else if was_in_last_line {
            self.scroll_to_caret(cx);
        } else {
            self.scroll_to_line_start(line, cx);
        }
        cx.notify();
    }

    /// To the end, or once the console has a size.
    pub fn show_console_end(&mut self, cx: &mut Context<Self>) {
        self.go_to_the_end(true, cx);
        if self.painted.get().size.height <= px(0.) {
            self.once_shown = Some(FirstScroll::End);
        }
        if let Some(console) = &mut self.console {
            console.was_scrolled_away = false;
        }
    }

    /// Folds what there is to fold in the lines from `first` on (`updateFoldings`).
    fn fold_console_from(&mut self, first: usize, cx: &mut Context<Self>) {
        let Some(folding) = self.console.as_ref().map(|console| console.folding) else { return };
        let document = self.document.clone();
        let text = |line: usize| String::from(document.line_slice(line, 0, document.line_len(line)));
        let start = |line: usize| document.char_index(line, 0);
        // The last line can still grow.
        let last = document.line_count() - 1;
        let mut found = Vec::new();
        let mut line = first;
        while line < last {
            let shown = text(line);
            let parts = (folding.in_line)(&shown).into_iter();
            found.extend(parts.map(|(part, placeholder)| (start(line) + part.start..start(line) + part.end, placeholder)));
            if !(folding.is_folded)(&shown) {
                line += 1;
                continue;
            }
            let (group, mut shown) = (line, shown);
            line += 1;
            while line < last {
                let next = text(line);
                if !(folding.is_folded)(&next) {
                    break;
                }
                (shown, line) = (next, line + 1);
            }
            let end = start(line - 1) + shown.trim_end_matches([' ', '\t']).chars().count();
            found.push((start(group)..end, shown.into()));
        }
        // The lines before that the first ones belong to.
        let before = first.checked_sub(1).filter(|_| first < last && (folding.is_folded)(&text(first)));
        let before = before.filter(|line| (folding.is_folded)(&text(*line))).map(start);
        if !found.is_empty() {
            self.change_folds(true, |folds| folds.add_console_folds(found, before.map(|line| (line, start(first)))), cx);
        }
    }

    /// The colors of an address in a console (`HYPERLINK_ATTRIBUTES`), other ones if it was the last that was opened.
    pub(super) fn console_link_key(&self, link: &WebLink) -> Option<&'static str> {
        let console = self.console.as_ref()?;
        Some(if console.followed.as_ref() == Some(&link.range) { "FOLLOWED_HYPERLINK_ATTRIBUTES" } else { "HYPERLINK_ATTRIBUTES" })
    }

    pub(super) fn is_over_console_link(&self) -> bool {
        self.console.as_ref().is_some_and(|console| console.is_over_link)
    }

    /// `EditorHyperlinkSupport`'s `mouseMoved` and `mouseExited`.
    pub(super) fn move_over_console(&mut self, at: Option<Point<Pixels>>, window: &Window, cx: &mut Context<Self>) {
        if self.console.is_none() {
            return;
        }
        let is_over_link = at.and_then(|at| self.offset_under(at, window, cx)).is_some_and(|offset| self.web_link_at(offset).is_some());
        if let Some(console) = self.console.as_mut().filter(|console| console.is_over_link != is_over_link) {
            console.is_over_link = is_over_link;
            cx.notify();
        }
    }

    pub(super) fn press_console(&mut self, at: Point<Pixels>) {
        if let Some(console) = &mut self.console {
            console.pressed_at = Some(at);
        }
    }

    /// `mouseReleased`: an address opens unless the mouse has moved since the press.
    pub(super) fn release_console(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let pressed = self.console.as_mut().and_then(|console| console.pressed_at.take());
        if pressed == Some(at)
            && let Some(offset) = self.offset_under(at, window, cx)
        {
            self.open_console_link(offset, cx);
        }
    }

    /// `getLinkNavigationRunnable`: opens the address with the character at `offset`, which isn't right after it. Whether there is one.
    pub(super) fn open_console_link(&mut self, offset: usize, cx: &mut Context<Self>) -> bool {
        let link = self.web_link_at(offset).filter(|link| self.console.is_some() && offset < link.range.end);
        let Some((link, console)) = link.zip(self.console.as_mut()) else { return false };
        console.followed = Some(link.range);
        cx.open_url(&link.address);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Keys = &["CONSOLE_NORMAL_OUTPUT"];
    const ERROR: Keys = &["CONSOLE_ERROR_OUTPUT"];

    fn folding() -> ConsoleFolding {
        ConsoleFolding {
            in_line: |line| line.find("-c").map(|at| (at..at + 5, "-c ...".into())).into_iter().collect(),
            is_folded: |line| line.contains('%'),
        }
    }

    fn console(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<Editor> {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        cx.add_window(|window, cx| Editor::console(folding(), window, cx))
    }

    fn folds(editor: &Editor) -> Vec<(Range<usize>, String, bool)> {
        editor.layout.folds.0.iter().map(|region| (region.range.clone(), region.placeholder.to_string(), region.collapsed)).collect()
    }

    #[gpui::test]
    fn prints_in_colors_that_do_not_grow(cx: &mut gpui::TestAppContext) {
        let window = console(cx);
        window
            .update(cx, |editor, _, cx| {
                editor.print(&[("one".into(), ERROR)], cx);
                editor.print(&[("two\n".into(), NORMAL), ("three\n".into(), NORMAL)], cx);
                let colors: Vec<_> = editor.names().iter().map(|span| (span.range.clone(), span.keys)).collect();
                assert_eq!(colors, [(0..3, ERROR), (3..13, NORMAL)]);
                assert_eq!(editor.caret, Position { line: 2, column: 0 });
                assert_eq!(editor.can_undo(cx), (false, false));
                editor.clear_console(cx);
                assert_eq!((editor.document.len_chars(), editor.names().len()), (0, 0));
            })
            .unwrap();
    }

    #[gpui::test]
    fn folds_lines_that_belong_together(cx: &mut gpui::TestAppContext) {
        let window = console(cx);
        window
            .update(cx, |editor, _, cx| {
                editor.print(&[("git -c a=b\n1%\n2% \n".into(), NORMAL)], cx);
                assert_eq!(folds(editor), [(4..9, "-c ...".into(), true), (11..16, "2% ".into(), true)]);
                // More of them join those before, as they are.
                editor.change_folds(true, |folds| folds.0[1].collapsed = false, cx);
                editor.print(&[("3%\n4%\n".into(), NORMAL)], cx);
                assert_eq!(folds(editor)[1..], [(11..23, "4%".into(), false)]);
                editor.print(&[("done\n5%\n".into(), NORMAL)], cx);
                assert_eq!(folds(editor)[1..], [(11..23, "4%".into(), false), (29..31, "5%".into(), true)]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn stays_at_the_end_until_the_caret_leaves_it(cx: &mut gpui::TestAppContext) {
        let window = console(cx);
        let mut within = gpui::VisualTestContext::from_window(window.into(), cx);
        let lines = |count: usize| [("line\n".repeat(count), NORMAL)];
        let print = |count: usize, cx: &mut gpui::VisualTestContext| {
            window.update(cx, |editor, _, cx| editor.print(&lines(count), cx)).unwrap();
            cx.run_until_parked_with_frame();
            window.update(cx, |editor, _, cx| (editor.scroll.y, editor.max_scroll(cx).y)).unwrap()
        };
        within.run_until_parked_with_frame();
        let (at, most) = print(500, &mut within);
        assert!(most > px(0.) && at == most);
        // Scrolled up: once it doesn't follow, and as long as the caret is elsewhere.
        window
            .update(&mut within, |editor, _, cx| {
                editor.scroll.y = px(0.);
                editor.scrolled_by_hand(cx);
            })
            .unwrap();
        assert_eq!(print(1, &mut within).0, px(0.));
        window.update(&mut within, |editor, _, cx| editor.move_caret_to(Position { line: 3, column: 2 }, cx)).unwrap();
        assert_eq!(print(1, &mut within).0, px(0.));
        window.update(&mut within, |editor, _, cx| editor.scroll_to_the_end(cx)).unwrap();
        let (at, most) = print(1, &mut within);
        assert_eq!(at, most);
    }

    #[gpui::test]
    fn forgets_what_was_printed_first(cx: &mut gpui::TestAppContext) {
        let window = console(cx);
        window
            .update(cx, |editor, _, cx| {
                editor.print(&[("ab".into(), ERROR), ("1%\n".into(), NORMAL)], cx);
                editor.print(&[("x".repeat(BUFFER_SIZE - 4), NORMAL)], cx);
                assert_eq!(editor.document.len_chars(), BUFFER_SIZE);
                assert_eq!(editor.names().iter().map(|span| span.range.clone()).collect::<Vec<_>>(), [0..1, 1..BUFFER_SIZE]);
                editor.print(&[("yz".into(), ERROR)], cx);
                let text = editor.document.rope().to_string();
                assert!(text.starts_with("%\nx") && text.ends_with("xyz"));
                let ranges: Vec<_> = editor.names().iter().map(|span| span.range.clone()).collect();
                assert_eq!(ranges, [0..BUFFER_SIZE - 2, BUFFER_SIZE - 2..BUFFER_SIZE]);
            })
            .unwrap();
    }
}
