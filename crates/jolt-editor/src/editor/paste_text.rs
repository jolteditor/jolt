// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CopyAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CutAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/PasteFromX11Action.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/PasteHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCopyPasteHelperImpl.java

//! Copying and pasting at every caret.

use std::ops::Range;

use jolt_ui::advanced_settings::{
    AT_CARET, ENTIRE_LINE_ABOVE_CARET, PASTE_COPIED_LINE, SKIP_COPY_WITHOUT_SELECTION, SKIP_SELECTING_COPIED_LINE, TRIM_IF_MIDDLE_LINE,
};
use jolt_ui::clipboard::{self, system_selection};

use super::carets::Change;
use super::*;
use crate::smart_keys::{Code, Edit as SmartEdit};
use crate::{SmartKeysSettings, pasting};

/// `ClipboardTextPerCaretSplitter`: the text each of `count` carets pastes, by what each caret copied or else the lines.
fn text_per_caret(text: &str, copied: Option<&[(usize, usize)]>, count: usize) -> Vec<String> {
    let text = crate::document::convert_line_separators(text);
    let parts: Vec<String> = match copied {
        Some([_]) => vec![text; count],
        Some(copied) => copied.iter().map(|(start, end)| text.chars().skip(*start).take(end - start).collect()).collect(),
        None => {
            let lines: Vec<_> = text.split('\n').map(str::to_owned).collect();
            if lines.len() == 1 || lines.len() == 2 && lines[1].is_empty() { vec![lines[0].clone(); count] } else { lines }
        }
    };
    parts.into_iter().chain(std::iter::repeat(String::new())).take(count).collect()
}

/// `PasteFromX11Action`, which pastes what was selected last in any program. A middle click performs it.
pub(super) const PASTE_SELECTION: &str = "EditorPasteFromX11";

/// Whether an action pastes, by itself without a choice.
pub(super) fn pastes(id: &str) -> bool {
    matches!(id, "$Paste" | "EditorPasteSimple" | PASTE_SELECTION)
}

/// `getContentsToPaste`: the text that one of the actions that paste has to paste.
pub(super) fn text_to_paste(id: &str, cx: &App) -> Option<String> {
    if id == PASTE_SELECTION { system_selection::read(cx) } else { clipboard::read(cx) }
}

impl Editor {
    /// `CaretModelImpl.updateSystemSelection`: what is selected can be pasted with the middle button. While the mouse drags, the
    /// selection isn't there yet.
    pub(super) fn share_selection(&mut self, cx: &mut Context<Self>) {
        if !system_selection::EXISTS || self.renderer_mode || self.drag.is_some() {
            return;
        }
        let selected = (self.anchor, self.caret, self.secondary.len());
        if std::mem::replace(&mut self.shared, selected) != selected
            && let Some(text) = self.selected_text()
        {
            // Drawing is no time to change what others may show.
            cx.defer(move |cx| system_selection::write(text, cx));
        }
    }

    fn selects_something(&self) -> bool {
        self.selection().is_some() || self.secondary.iter().any(|(anchor, caret)| anchor != caret)
    }

    /// `prepareSelectionToCopy`: with nothing selected, the lines of the carets are, which stay where they are. Whether nothing
    /// was.
    fn select_lines_to_copy(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selects_something() {
            return false;
        }
        let mut carets: Vec<_> =
            self.carets().into_iter().map(|own| CaretState::selecting(self.line_range(own.caret.line), own.caret)).collect();
        let own = carets.pop().expect("the primary caret");
        self.put_other_carets(carets);
        self.put_own_caret(own);
        self.merge_carets();
        cx.notify();
        true
    }

    /// The characters `ranges` with their colors, if the action copies those (`TextWithMarkupProcessor`).
    pub(super) fn rich(&self, ranges: &[Range<usize>], id: &str, cx: &App) -> Option<clipboard::Rich> {
        let settings = crate::GeneralSettings::get(cx);
        let wanted = id == "CopyAsRichText" || settings.rich_copy && id != "CopyAsPlainText";
        // It needs a file (`CopyHandler` with no `PsiFile` copies the text only).
        if !wanted || self.field_font.is_some() || self.one_line {
            return None;
        }
        self.document.parse(None);
        let theme = cx.theme();
        let named = settings.rich_copy_scheme.and_then(|name| jolt_ui::ColorSchemes::load(&name, cx).ok());
        // An editor's own font size goes with its own color scheme.
        let size = if named.is_some() { theme.editor_font_size } else { self.font(cx).1 };
        let scheme = named.as_deref().unwrap_or_else(|| theme.editor_scheme());
        let font = theme.editor_font();
        let id = cx.text_system().resolve_font(&font);
        let advance = |c| cx.text_system().advance(id, size, c).map(|advance| advance.width).ok();
        let defaults = crate::rich_copy::Defaults {
            foreground: scheme.default_foreground(),
            background: scheme.default_background(),
            monospaced: advance('l') == advance('W'),
            font: font.family.to_string(),
            font_size: size.into(),
            tab_size: self.document.tab_size(),
        };
        Some(crate::rich_copy::rich(&self.document, ranges, &defaults, |range| highlighting::looks(self.colored(range), scheme)))
    }

    pub(super) fn copy(&mut self, id: &str, cx: &mut Context<Self>) {
        if SKIP_COPY_WITHOUT_SELECTION.is_on() && !self.selects_something() {
            return;
        }
        let cuts = id == "$Cut";
        let (own, others, steps) = (self.own_caret(), self.other_carets(), self.undo.len());
        let lines = self.select_lines_to_copy(cx);
        // `getSelectedTextForClipboard`.
        let (mut text, mut carets, mut length, mut raw) = (String::new(), Vec::new(), 0, None);
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let single = self.secondary.is_empty();
        for (start, end) in self.ranges() {
            if !carets.is_empty() {
                text.push('\n');
                length += 1;
            }
            let mut part = self.document.text(self.char_index(start), self.char_index(end));
            if lines && !part.ends_with('\n') {
                part.push('\n');
            }
            if single && !lines {
                let range = self.char_index(start)..self.char_index(end);
                let code = Code::new(&self.document, range.clone(), SmartKeysSettings::get(cx));
                part = code.copied_from_yaml(&range).unwrap_or(part);
            }
            // `StringLiteralCopyPasteProcessor`: what is in a string comes out as what it stands for.
            if single && !lines && part.contains('\\') {
                let range = self.char_index(start)..self.char_index(end);
                let code = Code::new(&self.document, range.clone(), SmartKeysSettings::get(cx));
                let unescaped = if code.is_in_json_string(&range) {
                    pasting::unescape_json(&part)
                } else {
                    code.string_text(&range).and_then(|_| pasting::unescape(&part))
                };
                if let Some(unescaped) = unescaped {
                    raw = Some(std::mem::replace(&mut part, unescaped));
                }
            }
            let from = length;
            length += part.chars().count();
            carets.push((from, length));
            text += &part;
        }
        // `getSelectionTransferable` gives nothing for no text.
        if text.is_empty() {
            return;
        }
        let ranges: Vec<_> = self.ranges().iter().map(|(start, end)| self.char_index(*start)..self.char_index(*end)).collect();
        let rich = self.rich(&ranges, id, cx);
        // Pasting at the caret, IntelliJ doesn't say that it was a line.
        let copied = clipboard::Copied { lines: lines && PASTE_COPIED_LINE.choice() != AT_CARET, carets, raw };
        clipboard::write_copied(text, copied, rich, cx);
        if !cuts {
            self.end_sticky_selection(cx);
            // `restoreCaretStateIfNeeded`: the lines only show what was copied.
            if lines && SKIP_SELECTING_COPIED_LINE.is_on() {
                self.put_other_carets(others);
                self.put_own_caret(own);
                if self.field_font.is_none() {
                    self.mark_ranges(ranges.into_iter().map(|range| (range, "SEARCH_RESULT_ATTRIBUTES")).collect(), cx);
                }
                cx.notify();
            }
            return;
        }
        if self.secondary.is_empty() {
            let (start, end) = self.selected_chars();
            self.edit(start, end, "", false, cx);
        } else {
            self.many_edit("$Cut", "", cx);
        }
        // Undo goes back to before the command (`CommandBuilder.commandStarted`), when the lines weren't selected.
        if lines
            && self.undo.len() > steps
            && let Some(cut) = self.undo.last_mut()
        {
            (cut.caret_before, cut.extra_before) = (own, others);
        }
    }

    /// What pasting `text` over a range does.
    pub(super) fn pasted(&self, range: Range<usize>, text: &str, raw: Option<&str>, cx: &App) -> SmartEdit {
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        pasting::paste(&self.document, range, text, raw, SmartKeysSettings::get(cx))
    }

    pub(super) fn paste(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mut text) = text_to_paste(id, cx) else { return };
        let simple = id == "EditorPasteSimple";
        let copied = clipboard::copied(cx).filter(|_| id != PASTE_SELECTION);
        let mode = if copied.as_ref().is_some_and(|copied| copied.lines) { PASTE_COPIED_LINE.choice() } else { AT_CARET };
        let lines = mode == ENTIRE_LINE_ABOVE_CARET && !self.selects_something() && !self.one_line;
        // `insertStringAtCaret`: elsewhere than at a line's start.
        let trims = |end: Position| mode == TRIM_IF_MIDDLE_LINE && end.column > 0;
        if !lines && self.fill_virtual_space(false, cx) {
            self.join_next_step();
        }
        if !self.secondary.is_empty() {
            let carets = copied.map(|copied| copied.carets).filter(|carets| !carets.is_empty());
            let mut parts = text_per_caret(&text, carets.as_deref(), self.secondary.len() + 1);
            for (part, (_, end)) in parts.iter_mut().zip(self.ranges()) {
                if trims(end) {
                    *part = part.trim().to_owned();
                }
            }
            return if lines { self.paste_lines_at_carets(parts, cx) } else { self.paste_at_carets(parts, cx) };
        }
        let (start, end) = self.selected_chars();
        if trims(self.position_of(end)) {
            text = text.trim().to_owned();
        }
        let edit = if simple && !lines || self.one_line {
            SmartEdit::new(start..end, text.clone(), text.chars().count())
        } else if lines {
            self.document.parse(Some(highlighting::PARSE_BUDGET));
            pasting::paste_line(&self.document, start, &text, SmartKeysSettings::get(cx))
        } else {
            self.pasted(start..end, &text, copied.as_ref().and_then(|copied| copied.raw.as_deref()), cx)
        };
        let change = Change { range: edit.range, text: edit.text, caret: Some(edit.caret), selects: None };
        // `SmartEdit::caret` may be past the text, in what follows it.
        let caret = change.range.start + edit.caret;
        if !self.replace_at_carets(vec![Change { caret: Some(change.text.chars().count()), ..change }], false, cx) {
            self.anchor = None;
        }
        self.without_scrolling(|this| this.set_caret(this.position_of(caret), false, cx));
        self.scroll_to_caret(cx);
    }

    fn paste_at_carets(&mut self, parts: Vec<String>, cx: &mut Context<Self>) {
        let ranges = self.ranges().into_iter().zip(parts);
        let changes = ranges.map(|((start, end), text)| {
            let caret = Some(text.chars().count());
            Change { range: self.char_index(start)..self.char_index(end), text, caret, selects: None }
        });
        self.replace_at_carets(changes.collect(), false, cx);
    }

    /// Each caret's text above the line it is on.
    fn paste_lines_at_carets(&mut self, parts: Vec<String>, cx: &mut Context<Self>) {
        let carets = self.ranges();
        let mut changes: Vec<Change> = Vec::new();
        let mut line = None;
        for (index, (at, _)) in carets.iter().enumerate() {
            let part = parts[index].strip_suffix('\n').unwrap_or(&parts[index]);
            let start = self.document.char_index(at.line, 0);
            if line == Some(at.line) {
                let above = changes.len() - 1;
                changes[above].text += &format!("{part}\n");
            } else {
                changes.push(Change { range: start..start, text: format!("{part}\n"), caret: None, selects: None });
            }
            line = Some(at.line);
        }
        // The carets stay where they are in their lines.
        let placed: Vec<CaretState> = carets
            .iter()
            .map(|(at, _)| {
                let start = self.document.char_index(at.line, 0);
                let above = changes.iter().filter(|change| change.range.start <= start);
                let line = at.line + above.map(|change| change.text.matches('\n').count()).sum::<usize>();
                CaretState::at(Position { line, ..*at })
            })
            .collect();
        let placed = self.in_own_order(placed);
        let (first, last) = (changes[0].range.start, changes[changes.len() - 1].range.start);
        let mut value = String::new();
        let mut from = first;
        for change in changes {
            value += &self.document.text(from, change.range.start);
            value += &change.text;
            from = change.range.start;
        }
        self.replace_and_place(first..last, value, placed, false, cx);
        self.scroll_to_caret(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_viewer_takes_no_text_at_several_carets(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            jolt_ui::clipboard::keep_private(Some("x".into()), cx);
        });
        let window = cx.add_window(|window, cx| Editor::text_viewer("one\ntwo", window, cx));
        window
            .update(cx, |editor, window, cx| {
                let at = |line, column| Position { line, column };
                editor.put_carets(vec![(at(0, 1), at(0, 1)), (at(1, 2), at(1, 2))], 1);
                editor.perform(&PerformAction { id: "$Paste".into() }, window, cx);
                assert_eq!((editor.text().as_str(), editor.carets().len()), ("one\ntwo", 2));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_line_to_copy_is_selected_around_the_caret(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text("one\ntwo\nthree"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        window
            .update(cx, |editor, _, cx| {
                let at = |line, column| Position { line, column };
                editor.put_carets(vec![(at(0, 1), at(0, 1)), (at(1, 2), at(1, 2))], 1);
                assert!(editor.select_lines_to_copy(cx));
                let carets: Vec<_> = editor.carets().iter().map(|own| (own.caret, own.selection())).collect();
                assert_eq!(carets, [(at(0, 1), (at(0, 0), at(1, 0))), (at(1, 2), (at(1, 0), at(2, 0)))]);
                // What is selected now is what a second Copy takes.
                assert!(!editor.select_lines_to_copy(cx));
            })
            .expect("the window");
    }

    /// An editor with the caret in the second line of three.
    fn in_the_second_line(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<Editor> {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            jolt_ui::clipboard::keep_private(Some("before".into()), cx);
        });
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("one\n  two\nend")), window, cx));
        let at = Position { line: 1, column: 3 };
        window.update(cx, |editor, _, _| editor.put_carets(vec![(at, at)], 0)).expect("the window");
        window
    }

    /// The text, the caret and what is selected after the actions `ids`.
    fn after(ids: &[&str], window: gpui::WindowHandle<Editor>, cx: &mut gpui::TestAppContext) -> (String, Position, String) {
        let perform = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            for id in ids {
                editor.perform(&PerformAction { id: (*id).into() }, window, cx);
            }
            let (start, end) = editor.selected_chars();
            (editor.text(), editor.own_caret().caret, editor.document().text(start, end))
        };
        window.update(cx, perform).expect("the window")
    }

    #[gpui::test]
    fn without_a_selection_nothing_is_copied_if_so_set(cx: &mut gpui::TestAppContext) {
        let window = in_the_second_line(cx);
        jolt_ui::advanced_settings::load([(SKIP_COPY_WITHOUT_SELECTION.id, "true")]);
        for id in ["$Copy", "$Cut"] {
            let (text, caret, selected) = after(&[id], window, cx);
            assert_eq!((text.as_str(), caret, selected.as_str()), ("one\n  two\nend", Position { line: 1, column: 3 }, ""));
        }
        assert_eq!(cx.update(|cx| jolt_ui::clipboard::read(cx)).as_deref(), Some("before"));
        let (text, ..) = after(&["EditorSelectWord", "$Cut"], window, cx);
        assert_eq!(text, "one\n  \nend");
    }

    #[gpui::test]
    fn a_copied_line_can_stay_unselected(cx: &mut gpui::TestAppContext) {
        let window = in_the_second_line(cx);
        assert_eq!(after(&["$Copy"], window, cx).2, "  two\n");
        let window = in_the_second_line(cx);
        jolt_ui::advanced_settings::load([(SKIP_SELECTING_COPIED_LINE.id, "true")]);
        assert_eq!(after(&["$Copy"], window, cx).2, "");
        assert_eq!(cx.update(|cx| jolt_ui::clipboard::read(cx)).as_deref(), Some("  two\n"));
        // Cutting takes the line all the same.
        assert_eq!(after(&["$Cut"], window, cx).0, "one\nend");
    }

    #[gpui::test]
    fn a_copied_line_is_pasted_as_set(cx: &mut gpui::TestAppContext) {
        let pasted = |mode: &str, ids: &[&str], cx: &mut gpui::TestAppContext| {
            let window = in_the_second_line(cx);
            jolt_ui::advanced_settings::load([(SKIP_SELECTING_COPIED_LINE.id, "true"), (PASTE_COPIED_LINE.id, mode)]);
            after(ids, window, cx).0
        };
        let paste: &[&str] = &["$Copy", "$Paste"];
        assert_eq!(pasted("ENTIRE_LINE_ABOVE_CARET", paste, cx), "one\n  two\n  two\nend");
        assert_eq!(pasted("AT_CARET", paste, cx), "one\n  t  two\nwo\nend");
        assert_eq!(pasted("TRIM_IF_MIDDLE_LINE", paste, cx), "one\n  ttwowo\nend");
        // At a line's start it goes in as it is.
        assert_eq!(pasted("TRIM_IF_MIDDLE_LINE", &["$Copy", "EditorTextStart", "$Paste"], cx), "  two\none\n  two\nend");
    }

    #[test]
    fn carets_share_the_text() {
        assert_eq!(text_per_caret("a\nb", None, 3), ["a", "b", ""]);
        assert_eq!(text_per_caret("a\n", None, 2), ["a", "a"]);
        assert_eq!(text_per_caret("a\nb\nc", Some(&[(0, 3), (4, 5)]), 2), ["a\nb", "c"]);
        assert_eq!(text_per_caret("a\nb", Some(&[(0, 3)]), 2), ["a\nb", "a\nb"]);
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn the_middle_button_pastes_what_is_selected(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton};
        use jolt_ui::clipboard::system_selection;

        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(jolt_ui::popup_menu::ActionClicks(std::rc::Rc::new(|modifiers, button, clicks| {
                let pastes = !modifiers.modified() && button == MouseButton::Middle && clicks == 1;
                if pastes { vec!["EditorPasteFromX11".into()] } else { Vec::new() }
            })));
        });
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("one two\nend")), window, cx));
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let cx = &mut cx;
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        let place = |line, column| Position { line, column };
        window.update(cx, |editor, _, cx| (editor.put_carets(vec![(place(0, 4), place(0, 7))], 0), cx.notify())).unwrap();
        draw(cx);
        cx.update(|_, cx| assert_eq!(system_selection::read(cx).as_deref(), Some("two")));
        let (start, gutter) = window
            .update(cx, |editor, _, cx| {
                let bounds = editor.painted.get();
                let left = editor.text_left(bounds, &editor.gutter(cx), cx);
                (gpui::point(left, bounds.top() + px(5.)), gpui::point(bounds.left() + px(5.), bounds.top() + px(5.)))
            })
            .unwrap();
        for at in [gutter, start] {
            cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
            cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
            draw(cx);
        }
        let text = window.update(cx, |editor, _, _| editor.document().text(0, editor.document().len_chars())).unwrap();
        assert_eq!(text, "twoone two\nend");
    }
}
