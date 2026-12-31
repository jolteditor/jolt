// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/FoldingHintMouseMotionListener.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BraceHighlightingHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ShowContainerInfoHandler.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/EditorFragmentComponent.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/EditorFragmentHint.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/IndentsModelCaretListener.java

//! Lines of the editor with their gutter in a hint over the frame: those of what is folded, and above the editor what is
//! scrolled out of it, such as the line of the bracket that the one at the caret closes.

use std::ops::Range;
use std::time::Duration;

use gpui::{Subscription, Task};
use jolt_ui::current_theme::main_toolbar;

use super::indent_guides::{IndentGuide, indent_guides};
use super::projection::Projection;
use super::*;

/// `EditorFragmentHint.LINE_BORDER_THICKNESS`.
const LINE_BORDER: f32 = 1.;
/// `EditorFragmentHint.EMPTY_BORDER_THICKNESS`.
const EMPTY_BORDER: f32 = 2.;
/// `BraceHighlightingHandler.showScopeHint`.
const BRACKET_DELAY: Duration = Duration::from_millis(300);

/// What a hint is shown for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Subject {
    /// The folded part under the mouse, below its row.
    Folded,
    /// The bracket that matches the one at the caret.
    Bracket,
    /// The indent guide the caret is at.
    Guide,
    /// The arrow under the mouse, of a part that can be folded.
    Arrow,
    /// A declaration around the caret (Context Info).
    Declaration(Range<usize>),
}

impl Subject {
    fn shows_folds(&self) -> bool {
        !matches!(self, Self::Folded | Self::Guide)
    }

    /// `HintManager.HIDE_BY_ANY_KEY`: an action, a caret that moves or a press in the editor hides it.
    fn hides_by_any_key(&self) -> bool {
        *self != Self::Guide
    }
}

type Lines = std::ops::RangeInclusive<usize>;

struct Hint {
    subject: Subject,
    range: Range<usize>,
    /// The lines of the text.
    lines: Lines,
    /// Where the view was, what the text was and where the caret was.
    scroll: Point<Pixels>,
    text: ropey::Rope,
    caret: Position,
    number: usize,
    /// How its picture's lines go in rows, where that isn't as in the view.
    rows: Option<Rc<Projection>>,
    _keys: Option<Subscription>,
}

/// The hint, of which there is one at a time (`CURRENT_HINT`).
#[derive(Default)]
pub(super) struct FragmentHint {
    shown: Option<Hint>,
    /// How many have been shown.
    count: usize,
    /// Whether it is the editor of the selected tab, which alone tells of brackets.
    is_selected: bool,
    /// What the last frame had: the text, the caret, the view's place and the bracket.
    seen: Option<(ropey::Rope, Position, Option<Range<usize>>)>,
    scroll: Point<Pixels>,
    /// `myCurrentCaretGuide`.
    guide: Option<IndentGuide>,
    /// `FoldingHintMouseMotionListener.myCurrentFold`, once it has had its hint.
    arrow: Option<Range<usize>>,
    bracket: Option<Task<()>>,
    /// While what is folded is drawn as if it weren't: the lines whose numbers don't show.
    unnumbered: Vec<usize>,
}

impl Editor {
    /// `EditorFragmentHint.show`, and `showAt` for what is folded.
    pub(super) fn show_fragment(&mut self, subject: Subject, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let rope = self.document.rope();
        // `EditorFragmentHint.getLine`: not the line that only has its end in the range.
        let end = range.end.min(rope.len_chars());
        let mut blank = rope.chars_at(range.start.min(end)).take(end.saturating_sub(range.start)).take_while(|c| c.is_whitespace());
        let is_past_line = match blank.find(|c| *c == '\n') {
            Some(_) => true,
            None => range.start < end && rope.chars_at(range.start).take(end - range.start).all(char::is_whitespace),
        };
        let lines = self.position_of(range.start).line + usize::from(is_past_line)..=self.position_of(range.end).line;
        self.fragment.shown = None;
        cx.notify();
        if lines.is_empty() {
            return;
        }
        self.fragment.count += 1;
        let number = self.fragment.count;
        let keys = subject.hides_by_any_key().then(|| {
            let (this, owner) = (cx.weak_entity(), window.window_handle());
            on_any_key(cx, move |window, cx| {
                if window.window_handle() != owner {
                    return;
                }
                // Once the key's action has been performed, which can go on from what is shown (`EditorFragmentHint.hide`).
                let this = this.clone();
                cx.defer(move |cx| {
                    this.update(cx, |this, cx| {
                        if this.fragment.shown.as_ref().is_some_and(|hint| hint.number == number) {
                            this.fragment.shown = None;
                            cx.notify();
                        }
                    })
                    .ok();
                });
            })
        });
        self.fragment.shown = Some(Hint {
            subject,
            range,
            lines,
            scroll: self.scroll,
            text: self.document.rope().clone(),
            caret: self.caret,
            number,
            rows: None,
            _keys: keys,
        });
    }

    pub(super) fn hide_fragment(&mut self, of: impl Fn(&Subject) -> bool, cx: &mut Context<Self>) -> bool {
        let hides = self.fragment.shown.as_ref().is_some_and(|hint| of(&hint.subject));
        if hides {
            self.fragment.shown = None;
            cx.notify();
        }
        hides
    }

    /// Its tab, or that of another one, has been selected (`BackgroundHighlighter`'s `FileEditorManagerListener`).
    pub fn set_selected(&mut self, is_selected: bool, cx: &mut Context<Self>) {
        self.fragment.is_selected = is_selected;
        self.fragment.seen = None;
        cx.notify();
    }

    /// `HintManagerImpl.hideHints` with `HIDE_BY_ANY_KEY`; whether there was one.
    pub(super) fn hide_fragment_by_key(&mut self, cx: &mut Context<Self>) -> bool {
        self.hide_fragment(Subject::hides_by_any_key, cx)
    }

    pub(super) fn shows_fragment(&self, range: &Range<usize>) -> bool {
        self.fragment.shown.as_ref().is_some_and(|hint| hint.range == *range)
    }

    /// `getAvailableVisualLinesAboveEditor`.
    fn lines_above(&self, cx: &App) -> usize {
        let header = self.search_bar.as_ref().map_or(px(0.), |bar| bar.read(cx).height(cx));
        // From the content pane, which is below the frame's header.
        let y = self.painted.get().origin.y - header - main_toolbar::height(cx.theme());
        (f32::from(y).max(0.) as usize / self.metrics(cx).line_height as usize).max(2)
    }

    /// The row's top (`logicalPositionToXY`), and whether it is above the view.
    fn is_above_view(&self, offset: usize, cx: &App) -> bool {
        let place = self.position_of(offset);
        let row = self.projection(cx).map_or(place, |view| view.visual(place)).line;
        ((row as i32) * self.metrics(cx).line_height) < f32::from(self.scroll.y) as i32
    }

    /// Follows the caret: `IndentsModelCaretListener.caretPositionChanged` and `BraceHighlightingHandler.updateBraces`.
    pub(super) fn watch_fragments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != EditorKind::MainEditor || self.embedded.is_some() {
            return;
        }
        let found = self.highlighted_braces(cx);
        let bracket = match &found.braces[..] {
            [(one, true), (other, true), ..] => Some(if one.start < other.start { one.clone() } else { other.clone() }),
            _ => None,
        };
        // A hint shown before the view follows the caret would go with that. Nor does a newly shown editor's caret move.
        let has_scrolled = std::mem::replace(&mut self.fragment.scroll, self.scroll) != self.scroll || self.is_moving(cx);
        let is_new = self.fragment.seen.is_none();
        let rope = self.document.rope();
        let (same_text, same_caret, same_bracket) = match &self.fragment.seen {
            Some((text, caret, before)) => (text.is_instance(rope), *caret == self.caret, *before == bracket),
            None => (false, false, false),
        };
        if same_text && same_caret && same_bracket {
            return;
        }
        self.fragment.seen = Some((rope.clone(), self.caret, bracket.clone()));
        if !same_caret {
            let guide = self.caret_guide();
            if guide != self.fragment.guide {
                self.fragment.guide = guide;
                self.hide_fragment(|subject| *subject == Subject::Guide, cx);
                if let Some(guide) = guide.filter(|_| !has_scrolled && !is_new) {
                    self.show_guide(guide, window, cx);
                }
            }
        }
        self.fragment.bracket = bracket.map(|bracket| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(BRACKET_DELAY).await;
                this.update_in(cx, |this, window, cx| this.show_bracket(bracket, window, cx)).ok();
            })
        });
    }

    /// `IndentsModelImpl.getCaretIndentGuide`.
    fn caret_guide(&self) -> Option<IndentGuide> {
        let level = self.document.visual_column(self.caret.line, self.caret.column);
        if level == 0 {
            return None;
        }
        let guides = indent_guides(&self.document, self.caret.line, self.caret.line + 1).into_iter();
        // Its end isn't looked for.
        guides.map(|guide| IndentGuide { end: 0, ..guide }).find(|guide| guide.level == level)
    }

    /// `IndentsModelCaretListener.showHint`: the line that the guide belongs to, and what comes before it of the same construct.
    fn show_guide(&mut self, guide: IndentGuide, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.document.char_index(guide.opening, 0);
        if !self.is_above_view(start, cx) || self.is_near_sticky_line(guide.opening, cx) {
            return;
        }
        // `IndentGuides.findCodeConstructStartLine`.
        let text = start + self.document.line(guide.opening).chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let construct = self.position_of(self.document.construct_start(text)).line;
        let first = construct.max((guide.opening + 1).saturating_sub(self.lines_above(cx)));
        let range = self.document.char_index(first, 0)..self.document.char_index(guide.opening, self.document.line_len(guide.opening));
        self.show_fragment(Subject::Guide, range, window, cx);
    }

    /// `BraceHighlightingHandler.showScopeHint`: from the start of what the bracket belongs to, as much as fits above the editor.
    fn show_bracket(&mut self, bracket: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fragment.is_selected || !self.is_above_view(bracket.start, cx) {
            return;
        }
        let start = self.position_of(self.document.construct_start(bracket.start)).line;
        if self.is_near_sticky_line(start, cx) {
            return;
        }
        let first = start.max((self.position_of(bracket.end).line + 1).saturating_sub(self.lines_above(cx)));
        self.show_fragment(Subject::Bracket, self.document.char_index(first, 0)..bracket.end, window, cx);
    }

    /// `FoldingHintMouseMotionListener.mouseMoved`: the first lines of a part that starts above the view.
    pub(super) fn hover_fold_arrow(&mut self, fold: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        if fold.is_some() && self.fragment.arrow == fold {
            return;
        }
        self.fragment.arrow = None;
        let Some(fold) = fold.filter(|_| self.kind == EditorKind::MainEditor && !self.document.needs_parsing()) else {
            self.hide_fragment(|subject| *subject == Subject::Arrow, cx);
            return;
        };
        let start = self.document.folded_start(fold.clone());
        if !self.is_above_view(start.max(fold.start), cx) {
            self.hide_fragment(|subject| *subject == Subject::Arrow, cx);
            return;
        }
        let view = self.projection(cx);
        let row = |offset| {
            let place = self.position_of(offset);
            view.as_ref().map_or(place, |view| view.visual(place)).line
        };
        let above = (f32::from(self.scroll.y) as usize / self.metrics(cx).line_height as usize).saturating_sub(1);
        let last = Position { line: (row(start) + self.lines_above(cx)).min(above), column: 0 };
        let last = self.char_index(view.as_ref().map_or(last, |view| view.logical(last)));
        self.show_fragment(Subject::Arrow, start..last, window, cx);
        self.fragment.arrow = self.fragment.shown.is_some().then_some(fold);
    }

    /// Context Info: the innermost declaration around the caret that is out of view, and then the next one out.
    pub(super) fn show_context_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.document.parse(None);
        let shown = self.fragment.shown.take().and_then(|hint| match hint.subject {
            Subject::Declaration(range) => Some(range),
            _ => None,
        });
        cx.notify();
        let mut around = self.document.declarations(self.char_index(self.caret)).into_iter();
        if let Some(shown) = shown {
            around.by_ref().find(|range| *range == shown);
        }
        if let Some(range) = around.find(|range| self.is_above_view(range.start, cx)) {
            self.show_fragment(Subject::Declaration(range.clone()), range, window, cx);
        }
    }

    /// The hint, over the frame.
    pub(super) fn render_fragment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let hint = self.fragment.shown.as_ref()?;
        let is_over = hint.scroll != self.scroll
            || !hint.text.is_instance(self.document.rope())
            || hint.subject.hides_by_any_key() && hint.caret != self.caret
            || hint.subject == Subject::Folded && self.layout.folds.collapsed_at(hint.range.start) != Some(hint.range.clone());
        if is_over {
            self.fragment.shown = None;
            return None;
        }
        let (range, lines, subject) = (hint.range.clone(), hint.lines.clone(), hint.subject.clone());
        let is_below = subject == Subject::Folded;
        let line_height = self.metrics(cx).line_height as f32;
        let bounds = self.painted.get();
        let origin = bounds.origin.map(f32::from);
        let viewport = window.viewport_size().map(f32::from);
        let scroll = f32::from(self.scroll.y);
        let top_of = |offset| {
            let place = self.position_of(offset);
            self.projection(cx).map_or(place, |view| view.visual(place)).line as f32 * line_height
        };
        let around = 2. * (LINE_BORDER + EMPTY_BORDER);
        let y = if is_below {
            origin.y + top_of(range.start) + line_height - scroll
        } else {
            // Not over what still shows of the last line.
            let (top, view) = (top_of(range.end), scroll.trunc());
            let shown = if top < view && view < top + line_height { top + line_height - view + LINE_BORDER + EMPTY_BORDER } else { 0. };
            origin.y + shown
        };
        // As many of what is folded as there is room for.
        let room = if is_below { ((viewport.height - y) / line_height).max(0.) as usize } else { usize::MAX };
        let lines = *lines.start()..=(*lines.end()).min(lines.start().saturating_add(room));

        let Fragment { content, width, height } = self.picture(lines, subject.shows_folds(), window, cx);

        // `showUpward`.
        let y = if is_below { y } else { (y - height - around).max(0.) };
        let theme = cx.theme();
        let caret_row = theme.scheme_color("CARET_ROW_COLOR").filter(|_| is_below);
        let background = caret_row.unwrap_or_else(|| jolt_ui::current_theme::editor::background(theme));
        let border = theme.scheme_color("SELECTED_TEARLINE_COLOR");
        // `adjustHintPosition`: moved to the left where it would pass the frame's right edge.
        let x = (origin.x - LINE_BORDER - EMPTY_BORDER).min(viewport.width - width - around).max(0.);
        // `HIDE_BY_MOUSEOVER`. It is a picture: what is in it doesn't hear of the mouse.
        let cover = div().absolute().inset_0().occlude().cursor_default().on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
            this.hide_fragment(|_| true, cx);
        }));
        let hint = div().id("fragment-hint").absolute().left(px(x)).top(px(y));
        let hint = hint.p(px(EMPTY_BORDER)).bg(background).border(px(LINE_BORDER)).child(content).child(cover);
        let hint = hint.when_some(border, |hint, border| hint.border_color(border));
        // Placed in the window, not in the editor.
        Some(gpui::deferred(gpui::anchored().position(point(px(0.), px(0.))).child(div().size_0().child(hint))).into_any_element())
    }

    /// `createEditorFragmentComponent`: in the "pure painting mode" no lines are wrapped (`SoftWrapModelImpl.isSoftWrappingEnabled`).
    fn picture(&mut self, lines: Lines, shows_folds: bool, window: &mut Window, cx: &mut Context<Self>) -> Fragment {
        let folds = (!shows_folds).then(|| {
            self.fragment.unnumbered = self.unnumbered_lines(&(0..usize::MAX));
            std::mem::take(&mut self.layout.folds)
        });
        let wraps = std::mem::replace(&mut self.layout.soft, false);
        let own_rows = wraps || folds.is_some();
        let rows = own_rows.then(|| {
            let rows = self.layout.take_cache();
            self.layout.put_cache(self.fragment.shown.as_mut().and_then(|hint| hint.rows.take()));
            rows
        });
        let fragment = self.fragment(lines, window, cx);
        if let Some(rows) = rows {
            let own = self.layout.take_cache();
            if let Some(hint) = &mut self.fragment.shown {
                hint.rows = own;
            }
            self.layout.put_cache(rows);
        }
        self.layout.soft = wraps;
        if let Some(folds) = folds {
            self.layout.folds = folds;
            self.fragment.unnumbered = Vec::new();
        }
        fragment
    }

    /// `EditorFragmentComponent.createImageComponent`: whole lines of the text with their gutter.
    fn fragment(&mut self, lines: Lines, window: &mut Window, cx: &mut Context<Self>) -> Fragment {
        let line_height = self.metrics(cx).line_height as f32;
        let view = self.projection(cx);
        let visual = |line, column| {
            let place = Position { line, column };
            view.as_ref().map_or(place, |view| view.visual(place)).line
        };
        let first = visual(*lines.start(), 0);
        let last = lines.end() + 1;
        let last = if last < self.document.line_count() { visual(last, 0) } else { visual(last - 1, usize::MAX) + 1 };
        // The whole row where the lines after them are in it too.
        let rows = first..last.max(first + 1);
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let (metrics, (font, size)) = (self.metrics(cx), self.font(cx));
        let gutter = self.gutter(cx);
        let widest = rows
            .clone()
            .map(|row| {
                let length = document.line_len(row);
                f32::from(x_for_column(document, row, length, &metrics, font.clone(), size, self.gaps(row, cx), window))
            })
            .fold(0., f32::max);
        // `getMaxWidthInRange` with the text's inset, and `EditorUtil.getSpaceWidth(Font.PLAIN)`.
        let inset = if self.mirrored { f32::from(mirrored_text_inset(cx)) } else { 0. };
        let text_width = inset + widest.trunc() + metrics.space_width.round();
        let width = gutter.width + text_width;
        let height = rows.len() as f32 * line_height;
        let scroll = std::mem::replace(&mut self.scroll, point(px(0.), px(rows.start as f32 * line_height)));
        let mut frame = self.frame(window, cx);
        let mut icons = self.gutter_icons(&gutter, cx);
        icons.extend(self.pictured_fold_arrows(&gutter, window, cx));
        self.scroll = scroll;
        frame.thumbnail = true;
        // `setCaretVisible(false)`.
        frame.caret_visible = false;
        frame.unnumbered.append(&mut self.fragment.unnumbered);
        let content = div().relative().w(px(width)).h(px(height)).overflow_hidden();
        let content = if self.mirrored {
            // `ImageComponent`: the gutter's image comes first in any editor.
            let part = |left: f32, width: f32| div().absolute().left(px(left)).top_0().w(px(width)).h_full().overflow_hidden();
            let whole = || div().absolute().top_0().w(px(width)).h_full();
            let beside = whole().right_0().child(frame.clone().canvas(gutter, false)).children(icons);
            let text = whole().left_0().child(frame.canvas(gutter, false));
            content.child(part(0., gutter.width).child(beside)).child(part(gutter.width, text_width).child(text))
        } else {
            content.child(frame.canvas(gutter, false)).children(icons)
        };
        Fragment { content, width, height }
    }
}

/// `EditorFragmentComponent.ImageComponent`.
struct Fragment {
    content: gpui::Div,
    width: f32,
    height: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An editor on a class with a long method, 20 rows high and 40 characters wide, the view at a line.
    fn with_method<T>(
        line: usize,
        cx: &mut gpui::TestAppContext,
        act: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> T,
    ) -> T {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let body = "        call();\n".repeat(60);
        let mut document = Document::from_text(&format!(
            "class A {{\n    void method(int first, int second, int third,\n                int last) {{\n{body}    }}\n}}\n"
        ));
        document.set_language(jolt_util::machine_path::MachinePath::new("A.java"));
        assert!(document.parse(None));
        let window = cx.add_window(|window, cx| Editor::new(std::sync::Arc::new(document), window, cx));
        let acted = window.update(cx, |editor, window, cx| {
            let metrics = editor.metrics(cx);
            let width = editor.gutter(cx).width + 40. * metrics.space_width;
            editor.painted.set(Bounds::new(point(px(0.), px(200.)), size(px(width), metrics.line_height_px() * 20.)));
            editor.scroll.y = metrics.line_height_px() * line as f32;
            editor.set_selected(true, cx);
            show_sticky_lines(false, cx);
            act(editor, window, cx)
        });
        acted.unwrap()
    }

    fn show_sticky_lines(sticky_lines: bool, cx: &mut App) {
        let settings = EditorSettings { sticky_lines, ..EditorSettings::get(cx) };
        cx.set_global(settings);
    }

    fn bracket(editor: &Editor) -> Range<usize> {
        let at = editor.text().find("last) {").unwrap() + "last) ".len();
        at..at + 1
    }

    #[gpui::test]
    fn a_bracket_above_the_view_shows_from_its_declaration_on(cx: &mut gpui::TestAppContext) {
        let shown = |editor: &Editor| editor.fragment.shown.as_ref().map(|hint| hint.lines.clone());
        with_method(40, cx, |editor, window, cx| {
            editor.show_bracket(bracket(editor), window, cx);
            assert_eq!(shown(editor), Some(1..=2));
            assert!(editor.hide_fragment_by_key(cx));
            assert_eq!(shown(editor), None);
            // Its line is among the sticky ones.
            show_sticky_lines(true, cx);
            editor.show_bracket(bracket(editor), window, cx);
            assert_eq!(shown(editor), None);
            show_sticky_lines(false, cx);
            // Another tab's.
            editor.set_selected(false, cx);
            editor.show_bracket(bracket(editor), window, cx);
            assert_eq!(shown(editor), None);
        });
        // In view.
        with_method(1, cx, |editor, window, cx| {
            editor.show_bracket(bracket(editor), window, cx);
            assert_eq!(shown(editor), None);
        });
    }

    #[gpui::test]
    fn no_line_is_wrapped_in_the_picture(cx: &mut gpui::TestAppContext) {
        with_method(40, cx, |editor, window, cx| {
            let row = editor.metrics(cx).line_height as f32;
            editor.set_soft_wraps(true, cx);
            let rows = |editor: &Editor, cx: &App| editor.projection(cx).unwrap().doc.line_count();
            let before = rows(editor, cx);
            assert!(before > editor.document.line_count());
            editor.show_bracket(bracket(editor), window, cx);
            for shows_folds in [true, false] {
                assert_eq!(editor.picture(1..=2, shows_folds, window, cx).height, 2. * row);
                assert!(editor.soft_wraps());
                assert_eq!(rows(editor, cx), before);
            }
        });
    }
}
