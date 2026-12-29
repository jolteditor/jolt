// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBLabel.java (setCopyable)
// - platform/platform-api/src/com/intellij/openapi/ui/Messages.java (configureMessagePaneUi)
// - platform/platform-impl/src/com/intellij/openapi/wm/ex/IdeFocusTraversalPolicy.java (_accept)

//! Texts that can be selected and copied though not typed into: Swing's text panes that aren't editable, and copyable labels.
//!
//! What such a pane does with the mouse and with keys was found by trying them in the reference: it has the arrow for a cursor, takes
//! the focus from a press but isn't a Tab stop, and shows a faint caret that doesn't blink. A drag past the top of the text selects to
//! its start, one past the bottom to its end. ⌘T, or Ctrl+T elsewhere, frames the next link and moves the caret to it, with Shift the
//! one before, and with Space instead of T the link at the caret is followed.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Div, ElementId, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, ScrollHandle, SharedString, Styled, Window, canvas, div, fill, point, px,
    size,
};

use crate::clipboard::system_selection;
use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};
use crate::mouse_drag::{MouseDrag, track_drag};
use crate::text_field::{AREA_KEY_CONTEXT, KEY_CONTEXT, READ_ONLY_CARET, TextFieldKey};
use crate::text_metrics::java_advances_width;
use crate::text_moves::{Moves, selected_by_presses};
use crate::words::WordSettings;
use crate::wrapped_text::{ICON, Line, Run};
use crate::{ActiveTheme, FontMetrics, PerformAction};

/// What becomes of the selection once something else has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectableKind {
    /// It is given up (`JBLabel`'s focus listener).
    Label,
    /// It doesn't show until the focus is back (`JEditorPane`, `DefaultCaret.focusLost`).
    EditorPane,
    /// It turns gray on macOS (`JTextPane` with Aqua's delegate, which Darcula has none of its own for). Links keep their color in it.
    TextPane,
    /// That of an editor pane. It shows no caret (`JBHtmlPane`), and a drag from beside its text is left to the window, which it
    /// moves (`DocumentationWindowMoveListener`).
    Documentation,
}

impl SelectableKind {
    /// Aqua's delegate draws it.
    fn is_aqua(self) -> bool {
        self == Self::TextPane && cfg!(target_os = "macos")
    }
}

/// A piece of the text on a line.
struct Piece {
    /// Its first character in the text.
    start: usize,
    /// Where a caret is before each of its characters, and after the last one.
    carets: Vec<f32>,
    top: f32,
    height: f32,
    /// It is an icon, which doesn't look selected (`JBIconView`).
    is_icon: bool,
}

impl Piece {
    fn end(&self) -> usize {
        self.start + self.carets.len() - 1
    }

    /// Where a caret in front of a character is drawn, or behind the last one: the text before it is measured in whole pixels
    /// (`GlyphPainter1.modelToView`).
    fn x(&self, at: usize) -> f32 {
        let start = self.carets[0];
        start + (self.carets[at.saturating_sub(self.start).min(self.carets.len() - 1)] - start + 0.5).floor()
    }
}

/// Lines of text in a pane, which may have more of them.
pub struct LaidOut<'a> {
    pub lines: &'a [Line],
    pub runs: &'a [Run],
    pub font_size: Pixels,
    /// Its left top in the pane.
    pub at: Point<f32>,
    pub width: f32,
}

struct Row {
    start: usize,
    /// After its last character, before a line break.
    end: usize,
    /// Its line does in the next row.
    goes_on: bool,
    /// A line break ends it, and not its text.
    breaks: bool,
    top: f32,
    height: f32,
    /// What its text has for its lines, from side to side.
    across: Range<f32>,
    pieces: Vec<Piece>,
}

impl Row {
    /// Where a caret is that belongs to it and is as far right as one goes.
    fn last_caret(&self) -> usize {
        if self.goes_on { self.end.saturating_sub(1).max(self.start) } else { self.end }
    }

    /// The rectangle of a caret in front of a character, as tall as the piece it is in (`modelToView`).
    fn caret(&self, at: usize) -> Bounds<f32> {
        let (x, top, height) = match self.pieces.iter().rfind(|piece| piece.start <= at).or(self.pieces.first()) {
            Some(piece) => (piece.x(at), piece.top, piece.height),
            None => (self.across.start, self.top, self.height),
        };
        Bounds::new(point(x, top), size(1., height))
    }

    fn closest(&self, x: f32) -> usize {
        let carets = self.pieces.iter().flat_map(|piece| piece.carets.iter().zip(piece.start..));
        let distance = |caret: f32| (caret - x).abs();
        // Of two as far away the later one.
        let closest = carets.min_by(|(a, i), (b, j)| distance(**a).total_cmp(&distance(**b)).then(j.cmp(i)));
        closest.map_or(self.start, |(_, at)| at).min(self.last_caret())
    }
}

/// What a click on a link does.
pub type FollowLink = Rc<dyn Fn(&mut Window, &mut App)>;

struct Link {
    /// Its characters.
    range: Range<usize>,
    follow: FollowLink,
}

pub struct SelectableText {
    focus_handle: FocusHandle,
    chars: Vec<char>,
    rows: Vec<Row>,
    /// What the rows were made of.
    laid_out: Vec<(SharedString, f32, f32, f32)>,
    /// Characters.
    caret: usize,
    anchor: Option<usize>,
    /// Where moves up and down keep to (`Caret.setMagicCaretPosition`).
    magic_x: Option<f32>,
    /// A press that goes on selecting, and where what it selects starts.
    drag: Option<(MouseDrag, usize)>,
    /// That press has selected something, so that letting go on a link doesn't follow it.
    dragged: bool,
    /// Where the text was painted last, and how far its pane was scrolled then.
    area: Bounds<Pixels>,
    painted_offset: Point<Pixels>,
    /// The pane that it scrolls in.
    scroll: Option<ScrollHandle>,
    /// A press beside the text isn't for it.
    leaves_drags_beside: bool,
    links: Vec<Link>,
    /// The link that was gone to with the keys, which stays framed until another is.
    framed: Option<Range<usize>>,
    /// What it last told the system is selected.
    shared: (usize, usize),
    /// Its caret and selection when it was drawn last.
    drawn: (usize, usize, usize),
}

thread_local! {
    /// Those alive, for [`describe_focused`].
    static TEXTS: std::cell::RefCell<Vec<gpui::WeakEntity<SelectableText>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The state of the text with the focus, for the debug port.
pub(crate) fn describe_focused(window: &Window, cx: &App) -> Option<String> {
    let texts: Vec<_> = TEXTS.with_borrow(|texts| texts.iter().filter_map(|text| text.upgrade()).collect());
    texts.iter().map(|text| text.read(cx)).find(|text| text.focus_handle.is_focused(window)).map(|text| {
        let (start, end) = text.selection();
        format!("selectionStart={start} selectionEnd={end} caretPos={} text='{}'", text.caret, String::from_iter(&text.chars))
    })
}

impl SelectableText {
    fn new(focus_handle: Option<FocusHandle>, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        TEXTS.with_borrow_mut(|texts| {
            texts.retain(|text| text.upgrade().is_some());
            texts.push(this);
        });
        Self {
            // `IdeFocusTraversalPolicy`: Tab passes over it.
            focus_handle: focus_handle.unwrap_or_else(|| cx.focus_handle().tab_stop(false)),
            chars: Vec::new(),
            rows: Vec::new(),
            laid_out: Vec::new(),
            caret: 0,
            anchor: None,
            magic_x: None,
            drag: None,
            dragged: false,
            area: Bounds::default(),
            painted_offset: Point::default(),
            scroll: None,
            leaves_drags_beside: false,
            links: Vec::new(),
            framed: None,
            shared: (0, 0),
            drawn: (0, 0, 0),
        }
    }

    fn selection(&self) -> (usize, usize) {
        let anchor = self.anchor.unwrap_or(self.caret);
        (anchor.min(self.caret), anchor.max(self.caret))
    }

    /// Takes on the lines that are drawn. Another text has nothing selected (`JEditorPane.setText`).
    fn lay_out(&mut self, texts: &[LaidOut], window: &Window, cx: &App) {
        let pieces = texts.iter().flat_map(|text| {
            let pieces = text.lines.iter().flat_map(|line| line.pieces.iter().map(move |piece| (piece, line.top)));
            pieces.map(|(piece, top)| (piece.text.clone(), text.at.x + piece.x, piece.width, text.at.y + top))
        });
        let laid_out: Vec<_> = pieces.collect();
        if laid_out == self.laid_out && texts.iter().map(|text| text.lines.len()).sum::<usize>() == self.rows.len() {
            return;
        }
        let mut chars = Vec::new();
        let mut rows = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            if index > 0 {
                chars.push('\n');
            }
            Self::lay_out_text(text, &mut chars, &mut rows, window, cx);
        }
        if chars != self.chars {
            (self.caret, self.anchor, self.drag, self.framed) = (0, None, None, None);
            self.chars = chars;
        }
        (self.rows, self.laid_out, self.magic_x) = (rows, laid_out, None);
    }

    fn lay_out_text(text: &LaidOut, chars: &mut Vec<char>, rows: &mut Vec<Row>, window: &Window, cx: &App) {
        let LaidOut { lines, runs, font_size, at, width } = text;
        for (index, line) in lines.iter().enumerate() {
            let start = chars.len();
            let top = at.y + line.top;
            let pieces = line.pieces.iter().map(|piece| {
                let run = &runs[piece.run];
                let size = run.size.unwrap_or(*font_size);
                let metrics = FontMetrics::new(&piece.font.family, size, piece.font.weight, cx);
                let start = chars.len();
                chars.extend(piece.text.chars());
                let is_text = run.icon.is_none() && piece.text != "\t";
                let left = at.x + piece.x;
                let mut x = left + piece.padding.0;
                let mut carets = vec![x];
                if is_text {
                    for ch in piece.text.chars() {
                        x += f32::from(java_advances_width(ch.encode_utf8(&mut [0; 4]), &piece.font, size, window));
                        carets.push(x);
                    }
                    carets.pop();
                }
                carets.push(left + piece.width - piece.padding.1);
                Piece {
                    start,
                    carets,
                    top: top + line.ascent - metrics.ascent as f32,
                    height: metrics.height as f32,
                    is_icon: run.icon.is_some(),
                }
            });
            let pieces = pieces.collect();
            let end = chars.len();
            let is_last = index + 1 == lines.len();
            if line.breaks && !is_last {
                chars.push('\n');
            }
            let across = at.x..at.x + width;
            rows.push(Row {
                start,
                end,
                goes_on: !line.breaks && !is_last,
                breaks: line.breaks && !is_last,
                top,
                height: line.height,
                across,
                pieces,
            });
        }
    }

    fn row_of(&self, at: usize) -> usize {
        self.rows.partition_point(|row| row.start <= at).saturating_sub(1)
    }

    /// The row around a character, and the last place for a caret in it (`Utilities.getRowStart`, `getRowEnd`).
    fn row_at(&self, at: usize) -> (usize, usize) {
        self.rows.get(self.row_of(at)).map_or((0, 0), |row| (row.start, row.last_caret()))
    }

    /// Where the text is, also before the pane is drawn as it was scrolled since.
    fn origin(&self) -> Point<Pixels> {
        let offset = self.scroll.as_ref().map_or(self.painted_offset, |scroll| scroll.offset());
        self.area.origin + offset - self.painted_offset
    }

    /// The character that a place in the window is closest to (`CompositeView.viewToModel`).
    fn index_at(&self, position: Point<Pixels>) -> usize {
        let at = position - self.origin();
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let bottom = self.rows.last().map_or(0., |row| row.top + row.height);
        match y {
            y if y < 0. => 0,
            y if y > bottom => self.chars.len(),
            _ => {
                // Between two texts it is the end of the closer one, whose margin it is in. In a table it is in that of the cell.
                let distance = |range: Range<f32>, at: f32| (range.start - at).max(at - range.end).max(0.);
                let distance = |row: &Row| (distance(row.top..row.top + row.height, y), distance(row.across.clone(), x));
                let closer = |a: &&Row, b: &&Row| {
                    let (a, b) = (distance(a), distance(b));
                    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
                };
                // Of two as close the later one.
                self.rows.iter().rev().min_by(closer).map_or(0, |row| match y - row.top {
                    y if y < 0. => row.start,
                    y if y > row.height => row.end,
                    _ => row.closest(x),
                })
            }
        }
    }

    /// `DocumentationWindowMoveListener.hasTextAt`, there and a little beside it.
    fn has_text_near(&self, position: Point<Pixels>) -> bool {
        let has_text_at = |at: Point<Pixels>| {
            let index = self.index_at(at);
            let pieces = self.rows.get(self.row_of(index)).into_iter().flat_map(|row| &row.pieces);
            let piece = pieces.into_iter().find(|piece| (piece.start..piece.end()).contains(&index));
            piece.is_some_and(|piece| !piece.is_icon && !self.chars[piece.start..piece.end()].iter().all(|ch| ch.is_whitespace()))
        };
        [(0., 0.), (3., 0.), (-3., 0.), (0., 3.), (0., -3.)].iter().any(|(x, y)| has_text_at(position + point(px(*x), px(*y))))
    }

    fn move_to(&mut self, target: usize, extend: bool, cx: &mut Context<Self>) {
        self.anchor = extend.then(|| self.anchor.unwrap_or(self.caret));
        self.caret = target.min(self.chars.len());
        self.magic_x = None;
        self.reveal();
        cx.notify();
    }

    /// `DefaultCaret.adjustVisibility`: scrolls the pane to the caret.
    fn reveal(&self) {
        let Some((scroll, row)) = self.scroll.as_ref().zip(self.rows.get(self.row_of(self.caret))) else { return };
        let (view, offset) = (scroll.bounds(), scroll.offset());
        let top = self.origin().y + px(row.top) - view.top();
        let below = (top + px(row.height) - view.size.height).max(px(0.));
        let distance = below.min(top);
        if distance != px(0.) && (top < px(0.) || below > px(0.)) {
            scroll.set_offset(point(offset.x, (offset.y - distance).clamp(-scroll.max_offset().y, px(0.))));
        }
    }

    /// `NextVisualPositionAction` up or down, keeping to where the first such move started.
    fn move_row(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let row = self.row_of(self.caret);
        let Some(caret) = self.rows.get(row).map(|row| row.caret(self.caret)) else { return };
        let x = self.magic_x.unwrap_or(caret.origin.x);
        let next = if down { row + 1 } else { row.wrapping_sub(1) };
        let target = self.rows.get(next).map_or(self.caret, |row| row.closest(x));
        self.move_to(target, extend, cx);
        self.magic_x = Some(x);
    }

    /// `JTextComponent.copy`, which takes nothing without a selection. Returns whether there was one.
    fn copy(&self, cx: &mut App) -> bool {
        let text = self.selected_text();
        let copies = !text.is_empty();
        if copies {
            crate::clipboard::write(text, cx);
        }
        copies
    }

    pub fn selected_text(&self) -> String {
        let (start, end) = self.selection();
        let is_text = |ch: &&char| !ICON.starts_with(**ch);
        self.chars[start..end].iter().filter(is_text).collect()
    }

    /// Nothing is selected any more (`JTextComponent.select(0, 0)`).
    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        (self.caret, self.anchor, self.drag) = (0, None, None);
        cx.notify();
    }

    fn moves<T>(&self, cx: &App, of: impl FnOnce(&Moves) -> T) -> T {
        let row_at = |at| self.row_at(at);
        of(&Moves {
            chars: &self.chars,
            caret: self.caret,
            selection: self.selection(),
            row_at: &row_at,
            words: WordSettings::get(cx),
            one_line: true,
            in_field: false,
        })
    }

    /// A key of the pane's input map (`EditorPane.focusInputMap`).
    fn on_key(&mut self, key: &TextFieldKey, _: &mut Window, cx: &mut Context<Self>) {
        match (key.key.as_ref(), key.action.as_ref()) {
            ("up" | "ctrl-p", _) => self.move_row(false, false, cx),
            ("down" | "ctrl-n", _) => self.move_row(true, false, cx),
            ("shift-up", _) => self.move_row(false, true, cx),
            ("shift-down", _) => self.move_row(true, true, cx),
            // Those of a page scroll, which the pane around it does.
            ("pageup" | "pagedown", _) => cx.propagate(),
            (_, "select-all") => self.select_all(cx),
            (_, "copy-to-clipboard") => {
                self.copy(cx);
            }
            (_, action) => match self.moves(cx, |moves| moves.by_key(action)) {
                Some((target, extend)) => self.move_to(target, extend, cx),
                None => cx.propagate(),
            },
        }
    }

    /// An editor action of the keymap, which `TextComponentEditorAction` brings to every text component.
    fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "$SelectAll" => self.select_all(cx),
            "$Copy" | "EditorKillRingSave" if self.copy(cx) => {}
            id @ ("EditorUp" | "EditorDown" | "EditorUpWithSelection" | "EditorDownWithSelection") => {
                self.move_row(id.starts_with("EditorDown"), id.ends_with("Selection"), cx)
            }
            "EditorSelectWord" => {
                if let Some((anchor, caret)) = self.moves(cx, |moves| moves.extended_selection()) {
                    (self.anchor, self.caret) = (Some(anchor), caret);
                    cx.notify();
                }
            }
            id => match self.moves(cx, |moves| moves.by_action(id)) {
                Some((target, extend)) => self.move_to(target, extend, cx),
                None => cx.propagate(),
            },
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        (self.anchor, self.caret) = (Some(0), self.chars.len());
        cx.notify();
    }

    /// The keys for links (`EditorPane.focusInputMap`), which no action of the keymap is for: ⌘T is the usual one to update the project.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let is_held = if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control };
        if !is_held || modifiers.number_of_modifiers() != 1 + u8::from(modifiers.shift) {
            return;
        }
        match (key, modifiers.shift) {
            ("t", shift) => {
                let caret = self.caret;
                let mut starts = self.links.iter().map(|link| link.range.clone());
                let link = match shift {
                    false => starts.find(|link| link.start > caret),
                    true => starts.rfind(|link| link.start < caret),
                };
                if let Some(link) = link {
                    self.move_to(link.start, false, cx);
                    self.framed = Some(link);
                }
            }
            ("space", false) => {
                let at_caret = |link: &&Link| (link.range.start..=link.range.end).contains(&self.caret);
                if let Some(follow) = self.links.iter().find(at_caret).map(|link| link.follow.clone()) {
                    window.defer(cx, move |window, cx| follow(window, cx));
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `DefaultCaret.mousePressed`.
    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaves_drags_beside && !self.has_text_near(event.position) {
            return;
        }
        // No component behind it hears of the press, nor gets the focus from it.
        cx.stop_propagation();
        window.prevent_default();
        window.focus(&self.focus_handle, cx);
        self.dragged = false;
        let index = self.index_at(event.position);
        let from = match selected_by_presses(&self.chars, index, event.click_count, self.row_at(index)) {
            Some(((start, end), from)) => {
                (self.anchor, self.caret) = (Some(start), end);
                from
            }
            None => {
                self.move_to(index, event.modifiers.shift, cx);
                self.anchor.unwrap_or(index)
            }
        };
        self.drag = Some((MouseDrag::new(event.position), from));
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let is_inside = self.scroll.as_ref().map_or(self.area, |scroll| scroll.bounds()).contains(&event.position);
        let Some((drag, _)) = &mut self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        } else if drag.at != event.position {
            drag.move_to(event.position, is_inside, Self::select_dragged, cx);
            self.select_dragged(cx);
        }
    }

    fn select_dragged(&mut self, cx: &mut Context<Self>) {
        let Some((at, from)) = self.drag.as_ref().map(|(drag, from)| (drag.at, *from)) else { return };
        let index = self.index_at(at);
        if index != self.caret || self.anchor.is_some_and(|anchor| anchor != from) {
            self.anchor = Some(from);
            self.dragged = true;
            self.move_to(index, true, cx);
        }
    }

    /// `DefaultCaret.updateSystemSelection`: what is selected in the text with the focus can be pasted with the middle button.
    fn share_selection(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection();
        if system_selection::EXISTS && selection.0 < selection.1 && self.shared != selection {
            let text = self.selected_text();
            cx.defer(move |cx| system_selection::write(text, cx));
        }
        self.shared = selection;
    }
}

/// What a text that can be selected is.
pub struct Selectable {
    pub id: ElementId,
    pub kind: SelectableKind,
    /// The pane that it scrolls in, which follows a selection past its edges.
    pub scroll: Option<ScrollHandle>,
    /// What to focus it by. In dialogs it is a Tab stop (`LayoutFocusTraversalPolicy`), which it isn't by its own.
    pub focus_handle: Option<FocusHandle>,
    /// Those of all texts of which only one has something selected (`SingleTextSelectionHandler`).
    pub one_of: Vec<FocusHandle>,
}

impl Selectable {
    pub fn new(id: impl Into<ElementId>, kind: SelectableKind) -> Self {
        Self { id: id.into(), kind, scroll: None, focus_handle: None, one_of: Vec::new() }
    }
}

/// How a text shows what is selected in it, for the code that draws its pieces.
pub struct Selection {
    id: ElementId,
    state: Entity<SelectableText>,
    /// The characters that show as selected.
    shown: Range<usize>,
    /// Where each piece starts.
    starts: Vec<usize>,
    background: Hsla,
    foreground: Option<Hsla>,
    caret: Option<Hsla>,
}

impl Selection {
    /// Of texts that were laid out one after the other.
    pub fn new(of: Selectable, texts: &[LaidOut], window: &mut Window, cx: &mut App) -> Self {
        let Selectable { id, kind, scroll, focus_handle, one_of } = of;
        let state = window.use_keyed_state((id.clone(), "selection"), cx, |_, cx| SelectableText::new(focus_handle, cx));
        let is_focused = state.read(cx).focus_handle.is_focused(window);
        let has_focus = is_focused && window.is_window_active();
        state.update(cx, |text, cx| {
            text.lay_out(texts, window, cx);
            text.scroll = scroll;
            text.leaves_drags_beside = kind == SelectableKind::Documentation;
            if kind == SelectableKind::Label && !has_focus {
                text.anchor = None;
            }
            if has_focus {
                text.share_selection(cx);
            }
        });
        // `SingleTextSelectionHandler.caretUpdate`.
        let moved = state.update(cx, |text, _| {
            let (start, end) = text.selection();
            let now = (text.caret, start, end);
            std::mem::replace(&mut text.drawn, now) != now
        });
        if moved && !one_of.is_empty() {
            let texts: Vec<_> = TEXTS.with_borrow(|texts| texts.iter().filter_map(|text| text.upgrade()).collect());
            for other in texts.into_iter().filter(|text| *text != state) {
                let text = other.read(cx);
                let (start, end) = text.selection();
                if start < end && one_of.contains(&text.focus_handle) {
                    other.update(cx, |text, cx| {
                        text.deselect(cx);
                        text.drawn = (0, 0, 0);
                    });
                }
            }
        }
        let theme = cx.theme();
        let text = state.read(cx);
        let (start, end) = text.selection();
        // Leaving the window keeps it (`FocusEvent.isTemporary`).
        let shown = if is_focused || kind.is_aqua() { start..end } else { 0..0 };
        let caret = theme.color_or("EditorPane.caretForeground", 0xBBBBBB);
        let caret = match kind {
            // The runtime mixes it with the pane's background, which a label's has none of (`UIUtil.TRANSPARENT_COLOR`, a black one).
            SelectableKind::Label => crate::color_util::mix_percent(gpui::black(), caret, 50).opacity(0.5),
            SelectableKind::EditorPane | SelectableKind::TextPane | SelectableKind::Documentation => caret.opacity(READ_ONLY_CARET),
        };
        Self {
            id,
            shown,
            starts: text.rows.iter().flat_map(|row| row.pieces.iter().map(|piece| piece.start)).collect(),
            background: match has_focus || !kind.is_aqua() {
                true => theme.color_or("EditorPane.selectionBackground", 0x2E436E),
                false => theme.color_or("TextComponent.selectionBackgroundInactive", 0x0D293E),
            },
            foreground: (!kind.is_aqua()).then(|| theme.color_or("EditorPane.selectionForeground", 0xDFE1E5)),
            caret: (has_focus && kind != SelectableKind::Documentation).then_some(caret),
            state,
        }
    }

    /// The links in the texts: for each piece the number of the link it is a part of, and what follows that.
    pub fn links(self, pieces: impl IntoIterator<Item = Option<(usize, FollowLink)>>, cx: &mut App) -> Self {
        self.state.update(cx, |text, _| {
            let mut links: Vec<(usize, Link)> = Vec::new();
            for (piece, link) in text.rows.iter().flat_map(|row| &row.pieces).zip(pieces) {
                match (link, links.last_mut()) {
                    (Some((number, _)), Some((last, link))) if number == *last => link.range.end = piece.end(),
                    (Some((number, follow)), _) => links.push((number, Link { range: piece.start..piece.end(), follow })),
                    (None, _) => {}
                }
            }
            text.links = links.into_iter().map(|(_, link)| link).collect();
        });
        self
    }

    /// The text itself.
    pub fn text(&self) -> Entity<SelectableText> {
        self.state.clone()
    }

    /// The part of a piece that shows in another color, `index` counting the pieces of all lines.
    pub fn colored(&self, index: usize, text: &str) -> Option<(Range<usize>, Hsla)> {
        let start = *self.starts.get(index)?;
        let byte = |at: usize| text.char_indices().nth(at.saturating_sub(start)).map_or(text.len(), |(byte, _)| byte);
        let range = byte(self.shown.start)..byte(self.shown.end);
        Some((range, self.foreground?)).filter(|(range, _)| range.start < range.end)
    }

    /// Whether a click may follow a link: not the end of a drag that selected some of the text.
    pub fn follows_links(&self) -> impl Fn(&App) -> bool + use<> {
        let state = self.state.clone();
        move |cx| !state.read(cx).dragged
    }

    /// `place` with the text in it, on what shows as selected, and with what the mouse and keys do there. `under` is what is behind that.
    pub fn wrap(self, place: Div, under: Option<gpui::AnyElement>, text: impl IntoElement, cx: &App) -> Div {
        let Self { id, state, shown, background, caret, .. } = self;
        let selectable = state.read(cx);
        let mut quads: Vec<(Bounds<f32>, Hsla)> = Vec::new();
        for row in &selectable.rows {
            for piece in row.pieces.iter().filter(|piece| !piece.is_icon) {
                let (from, to) = (shown.start.max(piece.start), shown.end.min(piece.end()));
                if from < to {
                    let (left, right) = (piece.x(from), piece.x(to));
                    quads.push((Bounds::new(point(left, piece.top), size(right - left, piece.height)), background));
                }
            }
            // A line break is a view without a width, of which a pixel is drawn (`DefaultHighlightPainter.paintLayer`).
            if row.breaks && shown.contains(&row.end) {
                quads.push((row.caret(row.end), background));
            }
        }
        // `HTMLEditorKit`'s highlighter for them: `Graphics.drawRect` around each of the link's pieces.
        let framed = selectable.framed.clone().unwrap_or_default();
        let pieces = selectable.rows.iter().flat_map(|row| &row.pieces);
        let pieces = pieces.filter(|piece| piece.start < framed.end && piece.end() > framed.start);
        let frames: Vec<_> = pieces
            .map(|piece| {
                let (left, right) = (piece.x(piece.start), piece.x(piece.end()));
                Bounds::new(point(left, piece.top), size(right - left - 1., piece.height))
            })
            .collect();
        let frame_color = cx.theme().color_or("EditorPane.selectionBackground", 0x2E436E);
        let paint_frames = move |area: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
            for frame in &frames {
                let frame = Bounds::new(frame.origin + area.origin.map(f32::from), frame.size);
                let frame = [
                    Segment::Move(frame.left(), frame.top()),
                    Segment::Line(frame.right(), frame.top()),
                    Segment::Line(frame.right(), frame.bottom()),
                    Segment::Line(frame.left(), frame.bottom()),
                    Segment::Close,
                ];
                let paint = Paint { fill: None, stroke: Some(Stroke::new(frame_color, 1.)), normalize: StrokeControl::Normalize };
                java2d::paint_path(&frame, paint, area, window, cx);
            }
        };
        let row = selectable.rows.get(selectable.row_of(selectable.caret));
        let caret = caret.zip(row).map(|(color, row)| (row.caret(selectable.caret), color));
        let paint = |quads: Vec<(Bounds<f32>, Hsla)>| {
            let state = state.clone();
            let paint = move |area: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
                for (quad, color) in &quads {
                    let quad = quad.map(px);
                    window.paint_quad(fill(Bounds::new(area.origin + quad.origin, quad.size), *color));
                }
                state.update(cx, |text, _| {
                    text.area = area;
                    text.painted_offset = text.scroll.as_ref().map(|scroll| scroll.offset()).unwrap_or_default();
                });
            };
            canvas(|_, _, _| {}, paint).absolute().top_0().left_0().size_full()
        };
        let focus_handle = selectable.focus_handle.clone();
        let (keys, actions, presses, typed) = (state.clone(), state.clone(), state.clone(), state.clone());
        // The keymap's editor actions come before the pane's input map, as in a text field.
        let pane = div()
            .id(id)
            .key_context("Editor")
            .relative()
            .size_full()
            .track_focus(&focus_handle)
            .on_action(move |key: &TextFieldKey, window, cx| keys.update(cx, |text, cx| text.on_key(key, window, cx)))
            .on_action(move |action: &PerformAction, window, cx| actions.update(cx, |text, cx| text.perform(action, window, cx)))
            .on_key_down(move |event, window, cx| typed.update(cx, |text, cx| text.on_key_down(event, window, cx)))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| presses.update(cx, |text, cx| text.on_mouse_down(event, window, cx)))
            .children(under)
            .child(paint(quads))
            .child(canvas(|_, _, _| {}, paint_frames).absolute().top_0().left_0().size_full())
            .child(text)
            .children(caret.map(|caret| paint(vec![caret])))
            .child(track_drag(state, SelectableText::on_mouse_move, |text, _, _, _| text.drag = None));
        // The keys of a text of several lines (`EditorPane.focusInputMap`).
        let mut context = gpui::KeyContext::default();
        context.add(KEY_CONTEXT);
        context.add(AREA_KEY_CONTEXT);
        place.key_context(context).child(pane)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Modifiers, Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::wrapped_text::WrappedText;

    /// The texts of `RSelAlert` in the reference, a label under an editor pane.
    struct Texts {
        kinds: [SelectableKind; 2],
        followed: Rc<Cell<usize>>,
        elsewhere: FocusHandle,
        text: &'static str,
        /// The texts' own, where only one of them has a selection.
        one_of: Vec<FocusHandle>,
    }

    impl Render for Texts {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
            let run = |text: &str| Run::new(text.to_owned(), font.clone(), gpui::black());
            let runs = vec![run(self.text), run("a link"), run(" eight nine ten eleven twelve\nA new paragraph here.")];
            let texts = self.kinds.into_iter().enumerate().map(|(index, kind)| {
                let followed = self.followed.clone();
                let open = Rc::new(move |_: &SharedString, _: &mut Window, _: &mut App| followed.set(followed.get() + 1));
                let text = WrappedText::new(runs.clone(), 600., px(13.)).links(vec![None, Some("link".into()), None], open);
                div().h(px(100.)).child(text.selectable(Selectable {
                    focus_handle: self.one_of.get(index).cloned(),
                    one_of: self.one_of.clone(),
                    ..Selectable::new(("text", index), kind)
                }))
            });
            div().children(texts).child(div().track_focus(&self.elsewhere).size(px(10.)))
        }
    }

    const TEXT: &str = "One two three four five six\nseven ";

    fn texts(cx: &mut TestAppContext) -> (Entity<Texts>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
            crate::clipboard::keep_private(None, cx);
        });
        let kinds = [SelectableKind::EditorPane, SelectableKind::Label];
        let (texts, mut cx) =
            cx.add_window_view(|_, cx| Texts { kinds, followed: Rc::default(), elsewhere: cx.focus_handle(), text: TEXT, one_of: vec![] });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        (texts, cx)
    }

    fn mouse(at: (f32, f32), clicks: usize, cx: &mut VisualTestContext) {
        let event = MouseDownEvent { position: point(px(at.0), px(at.1)), click_count: clicks, first_mouse: false, ..Default::default() };
        cx.simulate_event(event);
    }

    fn drag(to: (f32, f32), cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(to.0), px(to.1)), MouseButton::Left, Modifiers::default());
        cx.run_until_parked_with_frame();
    }

    fn release(at: (f32, f32), cx: &mut VisualTestContext) {
        cx.simulate_mouse_up(point(px(at.0), px(at.1)), MouseButton::Left, Modifiers::default());
        cx.run_until_parked_with_frame();
    }

    fn focused(cx: &mut VisualTestContext) -> Entity<SelectableText> {
        let texts: Vec<_> = TEXTS.with_borrow(|texts| texts.iter().filter_map(|text| text.upgrade()).collect());
        let is_focused = |text: &Entity<SelectableText>, window: &Window, cx: &App| text.read(cx).focus_handle.is_focused(window);
        cx.update(|window, cx| texts.into_iter().find(|text| is_focused(text, window, cx))).expect("a text with the focus")
    }

    fn selected(cx: &mut VisualTestContext) -> String {
        let text = focused(cx);
        cx.update(|_, cx| text.read(cx).selected_text())
    }

    /// Where a caret in front of a character is in the first text, a little to the right.
    fn x(at: usize, cx: &mut VisualTestContext) -> f32 {
        let texts: Vec<_> = TEXTS.with_borrow(|texts| texts.iter().filter_map(|text| text.upgrade()).collect());
        cx.update(|_, cx| {
            let text = texts[0].read(cx);
            text.rows[text.row_of(at)].caret(at).origin.x + 1.
        })
    }

    /// The steps of `RLinkKeys` and `RLinkKeys2` in the reference.
    #[gpui::test]
    fn keys_go_through_links(cx: &mut TestAppContext) {
        gpui::actions!(selectable_text_test, [Elsewhere]);

        struct Linked(FocusHandle, Rc<std::cell::RefCell<Vec<SharedString>>>, Rc<Cell<bool>>);
        impl Render for Linked {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
                let run = |text: &str| Run::new(text.to_owned(), font.clone(), gpui::black());
                // The second link is in two runs.
                let texts = ["One ", "a link", " three four ", "another ", "one", " five six ", "the last", " seven."];
                let links = [None, Some("x"), None, Some("y"), Some("y"), None, Some("z"), None].map(|link| link.map(SharedString::from));
                let followed = self.1.clone();
                let open = Rc::new(move |link: &SharedString, _: &mut Window, _: &mut App| followed.borrow_mut().push(link.clone()));
                let text = WrappedText::new(texts.map(run).to_vec(), 600., px(13.)).links(links.to_vec(), open);
                let how = Selectable { focus_handle: Some(self.0.clone()), ..Selectable::new("text", SelectableKind::EditorPane) };
                let taken = self.2.clone();
                let elsewhere = move |_: &Elsewhere, _: &mut Window, cx: &mut App| {
                    if !taken.get() {
                        cx.propagate()
                    }
                };
                div().on_action(elsewhere).child(text.selectable(how))
            }
        }

        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
            cx.bind_keys([gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-t" } else { "ctrl-t" }, Elsewhere, None)]);
        });
        let (followed, taken) = (Rc::default(), Rc::new(Cell::new(false)));
        let (view, mut cx) = cx.add_window_view(|_, cx| Linked(cx.focus_handle(), Rc::clone(&followed), taken.clone()));
        let cx = &mut cx;
        view.update_in(cx, |view, window, cx| {
            window.activate_window();
            window.focus(&view.0, cx);
        });
        cx.run_until_parked_with_frame();
        let text = focused(cx);
        let mut press = |keys: &str| {
            cx.simulate_keystrokes(&keys.replace("secondary", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }));
            cx.run_until_parked_with_frame();
            text.read_with(cx, |text, _| (text.caret, text.framed.clone()))
        };
        let (first, second, last) = (4..10, 22..33, 43..51);
        assert_eq!(press("secondary-space"), (0, None));
        assert_eq!(press("secondary-shift-t"), (0, None));
        assert_eq!(press("secondary-t"), (4, Some(first.clone())));
        assert_eq!(press("secondary-t"), (22, Some(second.clone())));
        assert_eq!(press("secondary-space right secondary-space"), (23, Some(second.clone())));
        assert_eq!(press("secondary-t"), (43, Some(last.clone())));
        assert_eq!(press("secondary-t"), (43, Some(last)), "the last one");
        assert_eq!(press("secondary-shift-t"), (22, Some(second.clone())));
        assert_eq!(press("secondary-shift-t secondary-shift-t"), (4, Some(first)), "the first one");
        // The frame stays as the caret goes on. Behind a link's last character it can still be followed.
        let last_of_first = press("secondary-t secondary-shift-t right right right right right right secondary-space");
        assert_eq!(last_of_first, (10, Some(4..10)));
        assert_eq!(*followed.borrow(), ["y", "y", "x"]);
        // An action of the keymap with the same keys comes first.
        taken.set(true);
        assert_eq!(press("secondary-t"), (10, Some(4..10)));
        taken.set(false);
        assert_eq!(press("secondary-t"), (22, Some(second)));
    }

    #[gpui::test]
    fn one_of_a_dialogs_texts_has_a_selection(cx: &mut TestAppContext) {
        let (view, mut cx) = texts(cx);
        let cx = &mut cx;
        // A double click in the first text, then one in the second.
        let in_both = |cx: &mut VisualTestContext| {
            let mut all = Vec::new();
            for y in [8., 108.] {
                mouse((10., y), 2, cx);
                release((10., y), cx);
                all.push(focused(cx));
            }
            cx.update(|_, cx| all.iter().map(|text| text.read(cx).selected_text()).collect::<Vec<_>>())
        };
        view.update(cx, |view, cx| {
            view.kinds = [SelectableKind::EditorPane; 2];
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(in_both(cx), ["One", "One"]);
    }

    #[gpui::test]
    fn a_selection_takes_that_of_the_others(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (_, mut cx) = cx.add_window_view(|_, cx| Texts {
            kinds: [SelectableKind::EditorPane; 2],
            followed: Rc::default(),
            elsewhere: cx.focus_handle(),
            text: TEXT,
            one_of: vec![cx.focus_handle(), cx.focus_handle()],
        });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let mut press = |y: f32, clicks: usize| {
            mouse((10., y), clicks, cx);
            release((10., y), cx);
            focused(cx)
        };
        let first = press(8., 2);
        let second = press(108., 2);
        let third = press(108., 2);
        assert_eq!(second, third);
        cx.update(|_, cx| {
            assert_eq!((first.read(cx).selected_text(), second.read(cx).selected_text()), (String::new(), "One".to_owned()));
        });
    }

    #[gpui::test]
    fn drags_select_as_in_the_reference(cx: &mut TestAppContext) {
        let (_, mut cx) = texts(cx);
        let cx = &mut cx;
        // The reference has a line break at the start of its document, which is left out here.
        let link = TEXT.len();
        let from = (x(link, cx), 25.);
        let (second, far) = (x(1, cx), x(link + 27, cx));
        mouse(from, 1, cx);
        release(from, cx);
        let text = focused(cx);
        let second_row = cx.update(|_, cx| text.read(cx).rows[1].top);
        for (to, expected) in [
            ((second, -5.), TEXT),
            ((-10., 8.), TEXT),
            ((-10., 25.), "seven "),
            ((900., 8.), "\nseven "),
            ((900., 25.), "a link eight nine ten eleven twelve"),
            ((second, 50.), "a link eight nine ten eleven twelve\nA"),
            ((second, 60.), "a link eight nine ten eleven twelve\nA new paragraph here."),
            ((far, second_row), "a link eight nine ten eleve"),
            ((900., second_row - 1.), "\nseven "),
        ] {
            mouse(from, 1, cx);
            drag(to, cx);
            assert_eq!(selected(cx), expected, "to {to:?}");
            release(to, cx);
        }
        let (word, on) = ((x(link + 9, cx), 25.), (x(link + 24, cx), 25.));
        mouse(word, 2, cx);
        assert_eq!(selected(cx), "eight");
        drag(on, cx);
        assert_eq!(selected(cx), "eight nine ten el");
        release(on, cx);
        mouse(word, 3, cx);
        assert_eq!(selected(cx), "seven a link eight nine ten eleven twelve");
        drag((900., 8.), cx);
        assert_eq!(selected(cx), "\nseven a link ei");
        release((900., 8.), cx);
    }

    #[gpui::test]
    fn a_link_is_followed_unless_the_press_selected_something(cx: &mut TestAppContext) {
        let (texts, mut cx) = texts(cx);
        let cx = &mut cx;
        let followed = cx.update(|_, cx| texts.read(cx).followed.clone());
        let (at, on) = ((x(TEXT.len() + 1, cx), 25.), (x(TEXT.len() + 4, cx), 25.));
        mouse(at, 1, cx);
        release(at, cx);
        assert_eq!(followed.get(), 1);
        mouse(at, 1, cx);
        drag(on, cx);
        release(on, cx);
        assert_eq!((followed.get(), selected(cx).as_str()), (1, " li"));
    }

    #[gpui::test]
    fn keys_move_select_and_copy(cx: &mut TestAppContext) {
        let (_, mut cx) = texts(cx);
        let cx = &mut cx;
        let copied = |cx: &mut VisualTestContext| cx.update(|_, cx| crate::clipboard::read(cx));
        let at = (x(4, cx), 8.);
        mouse(at, 1, cx);
        release(at, cx);
        cx.simulate_keystrokes("secondary-c");
        assert_eq!(copied(cx), None);
        cx.simulate_keystrokes("shift-right shift-right secondary-c");
        assert_eq!(copied(cx).as_deref(), Some("tw"));
        cx.simulate_keystrokes("shift-down secondary-c");
        assert_eq!(copied(cx).as_deref(), Some("two three four five six\nseven "));
        // Nothing can be typed, cut or put in.
        cx.simulate_keystrokes("backspace secondary-x secondary-v");
        cx.simulate_keystrokes("secondary-a secondary-c");
        assert_eq!(
            copied(cx).as_deref(),
            Some("One two three four five six\nseven a link eight nine ten eleven twelve\nA new paragraph here.")
        );
    }

    #[gpui::test]
    fn only_a_label_forgets_its_selection(cx: &mut TestAppContext) {
        let (texts, mut cx) = texts(cx);
        let cx = &mut cx;
        let elsewhere = cx.update(|_, cx| texts.read(cx).elsewhere.clone());
        let x = x(5, cx);
        for (top, expected) in [(0., "two"), (100., "")] {
            mouse((x, top + 8.), 2, cx);
            release((x, top + 8.), cx);
            assert_eq!(selected(cx), "two");
            let text = focused(cx);
            cx.update(|window, cx| window.focus(&elsewhere, cx));
            cx.run_until_parked_with_frame();
            assert_eq!(cx.update(|_, cx| text.read(cx).selected_text()), expected);
        }
    }

    #[gpui::test]
    fn another_text_has_nothing_selected(cx: &mut TestAppContext) {
        let (texts, mut cx) = texts(cx);
        let cx = &mut cx;
        let at = (x(5, cx), 8.);
        mouse(at, 2, cx);
        release(at, cx);
        texts.update(cx, |_, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(selected(cx), "two");
        texts.update(cx, |texts, cx| {
            texts.text = "One two five\nseven ";
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(selected(cx), "");
    }

    /// A pane of three rows that scrolls, with something above the text.
    struct Scrolled {
        scroll: ScrollHandle,
    }

    impl Render for Scrolled {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            use gpui::StatefulInteractiveElement as _;
            let run = Run::new("row\n".repeat(12) + "row", crate::fonts::ui_font(&cx.theme().ui_font_family), gpui::black());
            let how = Selectable { scroll: Some(self.scroll.clone()), ..Selectable::new("text", SelectableKind::EditorPane) };
            let text = WrappedText::new(vec![run], 200., px(13.)).selectable(how);
            let content = div().child(div().h(px(20.))).child(text);
            div().id("pane").w(px(200.)).h(px(70.)).overflow_y_scroll().track_scroll(&self.scroll).child(content)
        }
    }

    #[gpui::test]
    fn a_drag_past_the_pane_scrolls_it(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Light", cx).expect("the theme"));
        let scroll = ScrollHandle::new();
        let (_, mut cx) = cx.add_window_view(|_, _| Scrolled { scroll: scroll.clone() });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        mouse((5., 30.), 1, cx);
        drag((5., 60.), cx);
        let before = scroll.offset().y;
        // Out of the pane it goes on by itself.
        drag((5., 90.), cx);
        for _ in 0..30 {
            // Also when no frame is drawn in between.
            cx.advance_clock(crate::mouse_drag::AUTOSCROLL_DELAY);
        }
        cx.run_until_parked_with_frame();
        assert!(scroll.offset().y < before);
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        assert!(selected(cx).ends_with("row\nrow"));
        drag((5., -10.), cx);
        for _ in 0..30 {
            cx.advance_clock(crate::mouse_drag::AUTOSCROLL_DELAY);
            cx.run_until_parked_with_frame();
        }
        // As far as the text's first row, not to what is above it.
        assert_eq!(scroll.offset().y, px(-20.));
        release((5., -10.), cx);
    }
}
