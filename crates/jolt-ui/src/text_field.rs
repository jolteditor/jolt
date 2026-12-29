// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaPasswordFieldUI.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/NextPrevWordHandler.java
// - platform/platform-api/src/com/intellij/ui/components/JBPasswordField.java
// - platform/util/ui/src/com/intellij/util/ui/SwingUndoUtil.java

//! A single-line text field (`JTextField` under `DarculaTextFieldUI`): text with a caret and a
//! selection, typed through gpui's input handler.
//!
//! It behaves as Swing's field does in IntelliJ: its keys are the look and feel's
//! (`TextField.focusInputMap`, Aqua's on macOS and Basic's elsewhere, with IntelliJ's undo and redo
//! from `SwingUndoUtil`), which IntelliJ's keymap leaves to it as its editor actions don't apply
//! outside an editor; the caret blinks every `TextField.caretBlinkRate` (500 ms) while the field
//! has the focus and shows again at each move; a double click selects a word and a triple click
//! the line, on the look and feel's word boundaries (`BreakIterator`); the text scrolls to keep
//! the caret in view; the pointer is the text cursor; text being composed is underlined. An owner
//! that handles some of those keys itself, as a popup's list moves on Up and Down, claims them
//! (`claim_keys`), as its listener would take them first in Swing. Keys the field doesn't bind
//! (Enter, Escape, ...) go on to the owner as the keymap's actions, and the owner also hears
//! [`TextFieldEvent`]s.
//!
//! It is a password field too ([`TextField::password`]).

use std::borrow::Cow;
use std::ops::Range;

use crate::clipboard::system_selection;
use crate::mouse_drag::MouseDrag;
use crate::scrollbar::{Axis, ScrollRange, Scrollbar};
use crate::text_drag;
use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, Edges, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Font, Hsla, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, SharedString, Styled, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point,
    px, size,
};

use crate::text_metrics::{java_advances_width, java_string_width};
pub use crate::text_rows::LineWrap;
use crate::text_rows::{Row, Rows};
use crate::{ActiveTheme, FontMetrics, PerformAction};

pub enum TextFieldEvent {
    Changed,
}

/// A key the field binds, as its look and feel's input map does: the key, which its owner may
/// claim, and the field's action for it (`DefaultEditorKit`'s names).
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub struct TextFieldKey {
    pub key: SharedString,
    pub action: SharedString,
}

/// The field's key context, under the editor keymap's "Editor": its bindings come first.
pub(crate) const KEY_CONTEXT: &str = "TextField";
/// What a text area has besides, one that takes tabs, and one that takes Enter.
pub(crate) const AREA_KEY_CONTEXT: &str = "TextArea";
const TABS_KEY_CONTEXT: &str = "TextAreaTabs";
const BREAKS_KEY_CONTEXT: &str = "TextAreaBreaks";
/// `JTextArea.getTabSize` and `PlainDocument`'s: from one tab stop to the next, in widths of an "m".
const TAB_SIZE: f32 = 8.;
/// What a password field shows for each character: `DarculaPasswordFieldUI.installDefaults` on macOS, `JPasswordField`'s own elsewhere.
const ECHO: char = if cfg!(target_os = "macos") { '•' } else { '*' };
/// The part of its color that the caret of a text has that is only read, as the reference draws it.
pub(crate) const READ_ONLY_CARET: f32 = 64. / 255.;
/// `TextField.caretBlinkRate`.
const BLINK_RATE: std::time::Duration = std::time::Duration::from_millis(500);

/// `TextField.focusInputMap` with IntelliJ's undo and redo (`SwingUndoUtil.addUndoRedoActions`):
/// Aqua's on macOS, Basic's elsewhere.
#[cfg(target_os = "macos")]
const KEYS: &[(&str, &str)] = &[
    ("alt-backspace", "delete-previous-word"),
    ("alt-delete", "delete-next-word"),
    ("alt-down", "caret-end-line-and-down"),
    ("alt-left", "caret-previous-word"),
    ("alt-right", "caret-next-word"),
    ("alt-up", "caret-begin-line-and-up"),
    ("ctrl-a", "caret-begin-line"),
    ("ctrl-b", "caret-backward"),
    ("ctrl-c", "copy-to-clipboard"),
    ("ctrl-d", "delete-next"),
    ("ctrl-e", "caret-end-line"),
    ("ctrl-f", "caret-forward"),
    ("ctrl-h", "delete-previous"),
    ("ctrl-insert", "copy-to-clipboard"),
    ("ctrl-n", "caret-end"),
    ("ctrl-p", "caret-begin"),
    ("ctrl-v", "paste-from-clipboard"),
    ("ctrl-w", "delete-previous-word"),
    ("ctrl-x", "cut-to-clipboard"),
    ("cmd-a", "select-all"),
    ("cmd-\\", "unselect"),
    ("cmd-c", "copy-to-clipboard"),
    ("cmd-down", "caret-end"),
    ("cmd-left", "caret-begin-line"),
    ("cmd-right", "caret-end-line"),
    ("cmd-up", "caret-begin"),
    ("cmd-v", "paste-from-clipboard"),
    ("cmd-x", "cut-to-clipboard"),
    ("cmd-z", "undo"),
    ("backspace", "delete-previous"),
    ("delete", "delete-next"),
    ("down", "caret-end-line"),
    ("end", "caret-end"),
    ("home", "caret-begin"),
    ("left", "caret-backward"),
    ("pagedown", "aqua-page-down"),
    ("pageup", "aqua-page-up"),
    ("right", "caret-forward"),
    ("up", "caret-begin-line"),
    ("shift-alt-left", "selection-previous-word"),
    ("shift-alt-right", "selection-next-word"),
    ("shift-cmd-down", "selection-end"),
    ("shift-cmd-left", "selection-begin-line"),
    ("shift-cmd-pagedown", "selection-page-right"),
    ("shift-cmd-pageup", "selection-page-left"),
    ("shift-cmd-right", "selection-end-line"),
    ("shift-cmd-up", "selection-begin"),
    ("shift-cmd-z", "redo"),
    ("shift-backspace", "delete-previous"),
    ("shift-delete", "cut-to-clipboard"),
    ("shift-down", "selection-end-line"),
    ("shift-end", "selection-end"),
    ("shift-home", "selection-begin"),
    ("shift-insert", "paste-from-clipboard"),
    ("shift-left", "selection-backward"),
    ("shift-pagedown", "selection-page-down"),
    ("shift-pageup", "selection-page-up"),
    ("shift-right", "selection-forward"),
    ("shift-up", "selection-begin-line"),
];
#[cfg(not(target_os = "macos"))]
const KEYS: &[(&str, &str)] = &[
    ("ctrl-c", "copy-to-clipboard"),
    ("ctrl-v", "paste-from-clipboard"),
    ("ctrl-x", "cut-to-clipboard"),
    ("ctrl-insert", "copy-to-clipboard"),
    ("shift-insert", "paste-from-clipboard"),
    ("shift-delete", "cut-to-clipboard"),
    ("shift-left", "selection-backward"),
    ("shift-right", "selection-forward"),
    ("ctrl-left", "caret-previous-word"),
    ("ctrl-right", "caret-next-word"),
    ("ctrl-shift-left", "selection-previous-word"),
    ("ctrl-shift-right", "selection-next-word"),
    ("ctrl-a", "select-all"),
    ("home", "caret-begin-line"),
    ("end", "caret-end-line"),
    ("shift-home", "selection-begin-line"),
    ("shift-end", "selection-end-line"),
    ("backspace", "delete-previous"),
    ("shift-backspace", "delete-previous"),
    ("ctrl-h", "delete-previous"),
    ("delete", "delete-next"),
    ("ctrl-delete", "delete-next-word"),
    ("ctrl-backspace", "delete-previous-word"),
    ("right", "caret-forward"),
    ("left", "caret-backward"),
    ("ctrl-\\", "unselect"),
    ("ctrl-z", "undo"),
    ("ctrl-shift-z", "redo"),
];
/// What `TextArea.focusInputMap` has besides; Aqua's fields have keys for most of it already.
#[cfg(target_os = "macos")]
const AREA_KEYS: &[(&str, &str)] = &[
    ("ctrl-n", "caret-down"),
    ("ctrl-p", "caret-up"),
    ("shift-alt-down", "selection-end-paragraph"),
    ("shift-alt-up", "selection-begin-paragraph"),
];
#[cfg(not(target_os = "macos"))]
const AREA_KEYS: &[(&str, &str)] = &[
    ("up", "caret-up"),
    ("down", "caret-down"),
    ("shift-up", "selection-up"),
    ("shift-down", "selection-down"),
    ("pageup", "page-up"),
    ("pagedown", "page-down"),
    ("shift-pageup", "selection-page-up"),
    ("shift-pagedown", "selection-page-down"),
    ("ctrl-home", "caret-begin"),
    ("ctrl-end", "caret-end"),
    ("ctrl-shift-home", "selection-begin"),
    ("ctrl-shift-end", "selection-end"),
];

/// Binds the field's keys in its context.
pub fn bind_keys(cx: &mut App) {
    // Control Tab alone goes on from an area that takes tabs (`BasicTextUI`'s focus traversal keys).
    const TABS_KEYS: &[(&str, &str)] = &[("tab", "insert-tab"), ("ctrl-tab", "focus-next")];
    // `TextArea.focusInputMap`.
    const BREAK_KEYS: &[(&str, &str)] = &[("enter", "insert-break")];
    let maps = [(KEYS, KEY_CONTEXT), (AREA_KEYS, AREA_KEY_CONTEXT), (TABS_KEYS, TABS_KEY_CONTEXT), (BREAK_KEYS, BREAKS_KEY_CONTEXT)];
    for (keys, context) in maps {
        cx.bind_keys(
            keys.iter().map(|&(key, action)| KeyBinding::new(key, TextFieldKey { key: key.into(), action: action.into() }, Some(context))),
        );
    }
}

use crate::text_moves::{Moves, selected_by_presses};
use crate::words::WordSettings;

/// A change Swing's undo manager keeps as one step (`AbstractDocument.DefaultDocumentEvent` under
/// `SwingUndoUtil`'s `UndoManager`): text inserted or removed at a character offset. Replacing
/// text is a removal and an insertion (`AbstractDocument.replace`), two steps.
#[derive(Clone, Debug)]
enum Edit {
    Insert { offset: usize, text: String },
    Remove { offset: usize, text: String },
}

impl Edit {
    fn text(&self) -> &str {
        match self {
            Self::Insert { text, .. } | Self::Remove { text, .. } => text,
        }
    }
}

/// How the field draws its text.
#[derive(Clone)]
pub struct TextFieldStyle {
    pub font: Font,
    pub font_size: Pixels,
    pub color: Hsla,
    pub placeholder_color: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    /// The text's baseline sits its ascent below the top, as a text area's first line does;
    /// otherwise the text is centered on its baseline (`UIUtil.getStringY`).
    pub top_aligned: bool,
    /// When the placeholder shows, the field being empty.
    pub placeholder: PlaceholderShows,
}

/// Where a text narrower than its field is (`JTextField.setHorizontalAlignment`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HorizontalAlignment {
    #[default]
    Leading,
    Center,
    /// As a spinner's.
    Right,
}

/// What a [`TextFilter`] lets in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filtered {
    Nothing,
    /// This in place of what was typed.
    Insert(String),
    /// This in place of the whole text.
    Everything(String),
}

/// Told the text without what is replaced, the character index something goes in at, and that.
pub type TextFilter = std::rc::Rc<dyn Fn(&str, usize, &str) -> Filtered>;

/// When an empty field shows its placeholder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaceholderShows {
    #[default]
    Always,
    /// While the field has focus, as the find bar's.
    Focused,
    /// While it hasn't, as a text area's empty text (`TextComponentEmptyText`).
    Unfocused,
}

thread_local! {
    /// The fields alive, for [`describe_focused`].
    static FIELDS: std::cell::RefCell<Vec<gpui::WeakEntity<TextField>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The focused field's state for the debug port, as the reference's inspection port reports a
/// `JTextComponent`'s: its selection, caret (character offsets) and text.
pub fn describe_focused(window: &Window, cx: &App) -> Option<String> {
    let fields: Vec<_> = FIELDS.with_borrow(|fields| fields.iter().filter_map(|field| field.upgrade()).collect());
    let focused = fields.into_iter().find(|field| field.read(cx).focus_handle.is_focused(window)).map(|field| {
        let field = field.read(cx);
        let (start, end) = match field.anchor {
            Some(anchor) => (anchor.min(field.caret), anchor.max(field.caret)),
            None => (field.caret, field.caret),
        };
        format!("selectionStart={start} selectionEnd={end} caretPos={} text='{}'", field.caret, field.shown())
    });
    focused.or_else(|| crate::selectable_text::describe_focused(window, cx))
}

/// How far a `JTextField` stays scrolled, in whole pixels, as it or its text changes: `FieldView.adjustAllocation` keeps the
/// scrolling within the text's rounded width, over one pixel less than the field's room.
fn kept_scroll(scroll: Pixels, text_width: Pixels, room: Pixels) -> Pixels {
    let furthest = (text_width.round() - room.floor() + px(1.)).max(px(0.));
    scroll.round().clamp(px(0.), furthest)
}

/// How far it scrolls to show its caret, which moved: `JTextField.scrollRectToVisible` brings the caret's rectangle into
/// view, which `MarginAwareCaret` makes longer by the field's left margin.
fn scroll_to_caret(scroll: Pixels, caret: Pixels, text_width: Pixels, room: Pixels, margin: Pixels) -> Pixels {
    let extent = room.floor() - px(1.);
    let scroll = kept_scroll(scroll, text_width, room);
    let start = caret.floor();
    // The rectangle is a pixel wide, rounded out.
    let end = (caret + px(1.)).ceil() + margin;
    let scroll = if start < scroll {
        start
    } else if end > scroll + extent {
        end - extent
    } else {
        scroll
    };
    kept_scroll(scroll, text_width, room)
}

/// The text as last painted.
struct Layout {
    bounds: Bounds<Pixels>,
    rows: Vec<Row>,
    line_height: Pixels,
}

impl Layout {
    /// The row with a caret in front of that byte of the text.
    fn row_of(&self, byte: usize) -> usize {
        row_of(&self.rows, byte)
    }
}

/// `FontMetrics.charWidth`, a whole number.
fn echo_width(echo: char, font: &Font, size: Pixels, window: &Window) -> Pixels {
    java_string_width(echo.encode_utf8(&mut [0; 4]), font, size, window)
}

fn row_of(rows: &[Row], byte: usize) -> usize {
    rows.partition_point(|row| row.start <= byte).saturating_sub(1)
}

pub struct TextField {
    text: String,
    /// Character indexes.
    caret: usize,
    anchor: Option<usize>,
    marked: Option<(usize, usize)>,
    placeholder: SharedString,
    focus_handle: FocusHandle,
    scroll_x: Pixels,
    style: Option<TextFieldStyle>,
    /// Holds several lines, as a `JTextArea` (see [`Self::set_multiline`]).
    multiline: bool,
    scroll_y: Pixels,
    latching: crate::latching_scroll::LatchingScroll,
    /// A text area's insets around its text, scrolled with it.
    insets: Edges<Pixels>,
    /// See [`Self::set_line_wrap`].
    wrap: LineWrap,
    /// See [`Self::set_takes_tabs`].
    takes_tabs: bool,
    /// See [`Self::set_takes_breaks`].
    takes_breaks: bool,
    /// A text area's scroll bars, vertical and horizontal (its owner places them).
    bars: Option<[Entity<Scrollbar>; 2]>,
    /// Whether the text needs its bars, as it was painted last.
    scrolls: [bool; 2],
    /// The caret moved: the next paint scrolls to it.
    reveal: bool,
    /// Where the caret was as a field of one line was painted last. Only a move of it scrolls the field.
    painted_caret: Option<usize>,
    /// Where moves up and down keep to (`Caret.setMagicCaretPosition`).
    magic_x: Option<Pixels>,
    /// The text's bounds and shaped lines at the last paint, for hit testing.
    layout: Option<Layout>,
    /// Where the text was painted last, also when there is none.
    painted: Bounds<Pixels>,
    /// What it took up then.
    area: Bounds<Pixels>,
    /// A press made before the field was laid out.
    pressed: Option<Point<Pixels>>,
    /// A press that goes on selecting, and where what it selects starts.
    drag: Option<(MouseDrag, usize)>,
    /// The caret and the selection's other end, while the caret shows where dragged text would go.
    dragged_over: Option<(usize, Option<usize>)>,
    /// The middle button went down here.
    middle_pressed: bool,
    /// What it last told the system is selected.
    shared: (usize, usize),
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// See [`Self::was_edited`].
    edited: bool,
    /// The caret's blink phase (`DefaultCaret`'s flasher), and the count that cancels a running
    /// blink.
    caret_visible: bool,
    blink_epoch: usize,
    blinking: bool,
    /// The keys the owner handles itself (see [`Self::claim_keys`]).
    claimed: Vec<&'static str>,
    /// See [`Self::clear_on_escape`].
    clears_on_escape: bool,
    align: HorizontalAlignment,
    /// See [`Self::set_filter`].
    filter: Option<TextFilter>,
    /// See [`Self::set_read_only`].
    read_only: bool,
    /// See [`Self::set_left_margin`].
    left_margin: Option<Pixels>,
    /// See [`Self::password`].
    is_password: bool,
    /// See [`Self::show_password`].
    echo: Option<char>,
    /// The placeholder is a `JBTextField`'s empty text, see [`Self::set_empty_text`].
    empty_text: bool,
    /// The text's baseline below the top, when the owner places it.
    baseline: Option<i32>,
    /// A disabled field shows its text in the inactive color (`TextField.inactiveForeground`).
    enabled: bool,
    /// See [`Self::set_disabled_color`].
    disabled_color: Option<Hsla>,
    /// The caret never shows (a `DefaultCaret` that isn't visible).
    caret_hidden: bool,
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let field = cx.weak_entity();
        FIELDS.with_borrow_mut(|fields| {
            fields.retain(|field| field.upgrade().is_some());
            fields.push(field);
        });
        Self {
            text: String::new(),
            caret: 0,
            anchor: None,
            marked: None,
            placeholder: SharedString::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_x: px(0.),
            multiline: false,
            scroll_y: px(0.),
            latching: Default::default(),
            insets: Edges::default(),
            wrap: LineWrap::None,
            takes_tabs: false,
            takes_breaks: false,
            bars: None,
            scrolls: [false, false],
            reveal: false,
            painted_caret: None,
            magic_x: None,
            style: None,
            enabled: true,
            disabled_color: None,
            layout: None,
            painted: Bounds::default(),
            area: Bounds::default(),
            pressed: None,
            drag: None,
            dragged_over: None,
            middle_pressed: false,
            shared: (0, 0),
            undo: Vec::new(),
            redo: Vec::new(),
            edited: false,
            caret_visible: true,
            blink_epoch: 0,
            blinking: false,
            claimed: Vec::new(),
            clears_on_escape: false,
            align: HorizontalAlignment::Leading,
            filter: None,
            read_only: false,
            left_margin: None,
            is_password: false,
            echo: None,
            empty_text: false,
            baseline: None,
            caret_hidden: false,
        }
    }

    /// One for a password (`JBPasswordField`): it shows a dot for each character, doesn't let the text be copied or cut, and has no
    /// undo. Moving by words goes to its ends, and a double click selects all of it.
    pub fn password(cx: &mut Context<Self>) -> Self {
        Self { is_password: true, echo: Some(ECHO), ..Self::new(cx) }
    }

    /// Whether a password field shows its text (`JPasswordField.setEchoChar`).
    pub fn show_password(&mut self, shows: bool, cx: &mut Context<Self>) {
        self.echo = (self.is_password && !shows).then_some(ECHO);
        cx.notify();
    }

    /// Says that there is a password that isn't shown (`JBPasswordField.setPasswordIsStored`).
    pub fn set_password_is_stored(&mut self, stored: bool, cx: &mut Context<Self>) {
        let hidden = || crate::popup_menu::ActionTexts::message("messages.IdeBundle", "text.password.hidden", &[], cx);
        let text = if stored { hidden().unwrap_or_default() } else { SharedString::default() };
        self.set_empty_text(text);
        cx.notify();
    }

    /// Keeps line breaks and shows each line on its own, as a `JTextArea`.
    pub fn set_multiline(&mut self, cx: &mut Context<Self>) {
        self.multiline = true;
        let bar = |axis: Axis, cx: &mut Context<Self>| {
            let field = cx.weak_entity();
            cx.new(move |_| {
                Scrollbar::new(axis, false, move |offset, _, cx| {
                    field
                        .update(cx, |field, cx| {
                            match axis {
                                Axis::Vertical => field.scroll_y = offset,
                                Axis::Horizontal => field.scroll_x = offset,
                            }
                            cx.notify();
                        })
                        .ok();
                })
            })
        };
        self.bars = Some([bar(Axis::Vertical, cx), bar(Axis::Horizontal, cx)]);
    }

    pub(crate) fn bars(&self) -> Option<[Entity<Scrollbar>; 2]> {
        self.bars.clone()
    }

    /// Whether there is more text than shows below and to the right.
    pub(crate) fn scrolls(&self) -> [bool; 2] {
        self.scrolls
    }

    pub(crate) fn set_insets(&mut self, insets: Edges<Pixels>) {
        self.insets = insets;
    }

    /// Whether a text area goes on with a long line in another row.
    pub fn set_line_wrap(&mut self, wrap: LineWrap, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.wrap = wrap;
            cx.notify();
        }
    }

    /// Lets Tab type a tab, as in a `JTextArea`, which leaves going to the next component to Control Tab. One that can only be read
    /// doesn't take it.
    pub fn set_takes_tabs(&mut self, takes: bool) {
        self.takes_tabs = takes;
    }

    /// Lets Enter start a new line, as in a `JTextArea`. Without it Enter goes on to the owner, as from a search field.
    pub fn set_takes_breaks(&mut self, takes: bool) {
        self.takes_breaks = takes;
    }

    /// How many lines the text has (`JTextArea.getLineCount`).
    pub fn line_count(&self) -> usize {
        if self.multiline { self.text.matches('\n').count() + 1 } else { 1 }
    }

    /// `DefaultEditorKit.InsertBreakAction`: a line break in place of the selection.
    pub fn insert_break(&mut self, cx: &mut Context<Self>) {
        let (start, end) = self.selection();
        self.replace(start, end, "\n", cx);
    }

    /// The line around the character `index`: its first character and its end, before the line break.
    fn line_at(&self, index: usize) -> (usize, usize) {
        if !self.multiline {
            return (0, self.len());
        }
        let chars: Vec<char> = self.text.chars().collect();
        let start = chars[..index].iter().rposition(|ch| *ch == '\n').map_or(0, |at| at + 1);
        let end = chars[index..].iter().position(|ch| *ch == '\n').map_or(chars.len(), |at| index + at);
        (start, end)
    }

    /// The row around the character `index`, which is its line where that isn't wrapped: its first character and the last place for a
    /// caret (`Utilities.getRowStart`, `getRowEnd`).
    fn row_at(&self, index: usize) -> (usize, usize) {
        match &self.layout {
            Some(layout) if self.wrap != LineWrap::None => {
                let row = &layout.rows[layout.row_of(self.shown_byte(index))];
                (self.character(row.start), self.character(row.last_caret()))
            }
            _ => self.line_at(index),
        }
    }

    /// The text as it is drawn.
    fn shown(&self) -> Cow<'_, str> {
        match self.echo {
            Some(echo) => std::iter::repeat_n(echo, self.len()).collect::<String>().into(),
            None => self.text.as_str().into(),
        }
    }

    /// The character that a byte of the text as it was drawn is in.
    fn character(&self, byte: usize) -> usize {
        match self.echo {
            Some(echo) => (byte / echo.len_utf8()).min(self.len()),
            None => self.text[..self.text.floor_char_boundary(byte)].chars().count(),
        }
    }

    /// Where a character is in the text as it is drawn.
    fn shown_byte(&self, character: usize) -> usize {
        match self.echo {
            Some(echo) => character.min(self.len()) * echo.len_utf8(),
            None => self.byte(character),
        }
    }

    /// `NextVisualPositionAction` up or down: to the next row, keeping to where the first such move started.
    fn move_line(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let byte = self.shown_byte(self.caret);
        let Some(layout) = &self.layout else { return };
        let row = layout.row_of(byte);
        let x = self.magic_x.unwrap_or_else(|| layout.rows[row].x(byte));
        let next = if down { row + 1 } else { row.wrapping_sub(1) };
        let target = layout.rows.get(next).map_or(self.caret, |row| self.character(row.closest(x)));
        self.move_to(target, extend, cx);
        self.magic_x = Some(x);
    }

    /// `VerticalPageAction`: as many whole rows up or down as show at a time, and the text with the caret; beyond the first and the last
    /// row to the text's ends.
    fn move_page(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let byte = self.shown_byte(self.caret);
        let Some(layout) = &self.layout else { return };
        let row = layout.row_of(byte);
        let x = self.magic_x.unwrap_or_else(|| layout.rows[row].x(byte));
        let page = ((layout.bounds.size.height / layout.line_height).floor() as usize).max(1);
        let next = if down { row.checked_add(page) } else { row.checked_sub(page) };
        let target = match next.map(|next| layout.rows.get(next)) {
            Some(Some(row)) => self.character(row.closest(x)),
            Some(None) => self.len(),
            None => 0,
        };
        let distance = layout.line_height * page as f32;
        self.scroll_y = (self.scroll_y + if down { distance } else { -distance }).max(px(0.));
        self.move_to(target, extend, cx);
        self.magic_x = Some(x);
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the whole text and selects it, as a field filled in by code is.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace_by_code(text);
        self.anchor = Some(0);
        self.caret = self.len();
        self.marked = None;
        self.edited = false;
        self.reveal = true;
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    /// The changes made before can't be taken back from another text (`JBTextField.setText`), but an area takes this one back too.
    fn replace_by_code(&mut self, text: &str) {
        // A field with one line has blanks for the breaks in its text (`filterNewlines`), whoever sets it.
        let text = if self.multiline { text.to_owned() } else { text.replace(['\n', '\r'], " ") };
        if self.text == text {
            return;
        }
        let old = std::mem::replace(&mut self.text, text.clone());
        self.redo.clear();
        if self.multiline {
            let edits = [Edit::Remove { offset: 0, text: old }, Edit::Insert { offset: 0, text }];
            self.undo.extend(edits.into_iter().filter(|edit| !edit.text().is_empty()));
        } else {
            self.undo.clear();
        }
    }

    /// Selects the characters from `start` to `end`, the caret at `end`.
    pub fn select_range(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        self.anchor = Some(start.min(self.len()));
        self.caret = end.min(self.len());
        self.magic_x = None;
        cx.notify();
    }

    /// Replaces the whole text by code, the caret and the selection where they were, at its end where they were at the old
    /// one's (an editor's text set).
    pub fn swap_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let old = self.len();
        self.replace_by_code(text);
        let new = self.len();
        let moved = |at: usize| if at == old && old > 0 { new } else { at.min(new) };
        self.caret = moved(self.caret);
        self.anchor = self.anchor.map(moved);
        self.marked = None;
        self.edited = false;
        self.reveal = true;
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    /// Whether the last change of the text was the user's rather than its owner's.
    pub fn was_edited(&self) -> bool {
        self.edited
    }

    /// Never shows the caret, as a field that isn't typed into.
    pub fn hide_caret(&mut self) {
        self.caret_hidden = true;
    }

    /// Replaces the text with the caret before it, nothing selected (`setText`, `setCaretPosition(0)`).
    pub fn show_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.set_text(text, cx);
        self.move_to(0, false, cx);
    }

    /// Puts the caret after the text, nothing selected.
    pub fn move_to_end(&mut self, cx: &mut Context<Self>) {
        self.move_to(self.len(), false, cx);
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.anchor = Some(0);
        self.caret = self.len();
        cx.notify();
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    /// Shows `text` while the field is empty as a `JBTextField` does (`TextComponentEmptyText`): a
    /// `SimpleColoredComponent` laid over the field inside its margin less the component's ipad,
    /// which puts the text a pixel right of where typed text starts and, inside Darcula's 2 pixel
    /// margin, a line centered a pixel lower in a box 2 pixels shorter.
    pub fn set_empty_text(&mut self, text: impl Into<SharedString>) {
        self.placeholder = text.into();
        self.empty_text = true;
    }

    /// Puts the text's baseline `baseline` pixels below the field's top, as a component that lays
    /// its text out itself does (an editor's ascent); by default it is centered as Swing centers.
    pub fn baseline(&self) -> Option<i32> {
        self.baseline
    }

    pub fn set_baseline(&mut self, baseline: Option<i32>) {
        self.baseline = baseline;
    }

    pub fn set_alignment(&mut self, align: HorizontalAlignment) {
        self.align = align;
    }

    /// Puts what goes into the text in the hands of `filter`, for typed and pasted text (`PlainDocument.insertString`).
    pub fn set_filter(&mut self, filter: TextFilter) {
        self.filter = Some(filter);
    }

    /// Keeps the text from being typed into, though it can be selected and copied (`setEditable(false)`).
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Scrolls the text as a `JTextField` with this margin before its text does, which keeps as much in view after the
    /// caret (`MarginAwareCaret`).
    pub fn set_left_margin(&mut self, margin: Pixels) {
        self.left_margin = Some(margin);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Enables or disables the field: a disabled one shows its text in the inactive color.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    /// The text's color while the field is disabled, other than the look and feel's (`setDisabledTextColor`).
    pub fn set_disabled_color(&mut self, color: Option<Hsla>) {
        self.disabled_color = color;
    }

    pub fn set_style(&mut self, style: TextFieldStyle) {
        self.style = Some(style);
    }

    /// `Component.hasFocus`: focused, in the window that has the focus.
    pub fn has_focus(&self, window: &Window) -> bool {
        self.is_focused(window) && window.is_window_active()
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Gives `field` the keyboard focus.
    pub fn focus(field: &gpui::Entity<Self>, window: &mut Window, cx: &mut App) {
        let handle = field.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte(&self, char_index: usize) -> usize {
        self.text.char_indices().nth(char_index).map_or(self.text.len(), |(byte, _)| byte)
    }

    /// The caret's character index (`getCaretPosition`).
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Whether some of the text is selected.
    pub fn has_selection(&self) -> bool {
        let (start, end) = self.selection();
        start < end
    }

    /// The caret's rectangle in the window, a pixel wide, in a field of one line (`modelToView`).
    pub fn caret_bounds(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        self.bounds_at(self.caret, window, cx)
    }

    /// The rectangle of a caret at a character.
    pub fn bounds_at(&self, character: usize, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        if self.multiline {
            return None;
        }
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let before = match self.echo {
            Some(echo) => echo_width(echo, &font, theme.ui_font_size, window) * character.min(self.len()) as f32,
            None => px(crate::text_metrics::java_text_width(&self.text[..self.byte(character)], &font, theme.ui_font_size, window)),
        };
        let (x, bounds) = (before - self.scroll_x, self.painted);
        // At whole pixels, as Swing has it.
        Some(Bounds::new(point((bounds.origin.x + x).floor(), bounds.origin.y), size(px(1.), bounds.size.height)))
    }

    fn selection(&self) -> (usize, usize) {
        let anchor = self.anchor.unwrap_or(self.caret);
        (anchor.min(self.caret), anchor.max(self.caret))
    }

    /// What is selected (`getSelectedText`), or nothing.
    pub fn selected_text(&self) -> String {
        let (start, end) = self.selection();
        self.text[self.byte(start)..self.byte(end)].to_owned()
    }

    fn replace(&mut self, mut start: usize, mut end: usize, text: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // Line breaks are not part of a single-line field.
        let mut text = if self.multiline { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.replace(['\n', '\r'], " ") };
        if let Some(filter) = self.filter.as_ref().filter(|_| !text.is_empty()) {
            // The text it replaces is removed first, also where nothing is let in.
            let rest: String = self.text.chars().take(start).chain(self.text.chars().skip(end)).collect();
            match filter(&rest, start, &text) {
                Filtered::Nothing if start == end => return,
                Filtered::Nothing => text.clear(),
                Filtered::Insert(allowed) => text = allowed,
                Filtered::Everything(whole) => (start, end, text) = (0, self.len(), whole),
            }
        }
        let (start_byte, end_byte) = (self.byte(start), self.byte(end));
        if end > start && !self.is_password {
            self.undo.push(Edit::Remove { offset: start, text: self.text[start_byte..end_byte].to_owned() });
        }
        if !text.is_empty() && !self.is_password {
            self.undo.push(Edit::Insert { offset: start, text: text.clone() });
        }
        if end > start || !text.is_empty() {
            self.redo.clear();
        }
        self.text.replace_range(start_byte..end_byte, &text);
        self.caret = start + text.chars().count();
        self.anchor = None;
        self.edited = true;
        self.show_caret(cx);
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    /// The keys the owner handles itself: the field passes them on (as a key listener of the
    /// owner's takes them before the field's bindings in Swing), to the keymap's actions and the
    /// owner's own bindings, while it has one line (`ScrollingUtil.isMultiline`). Names as gpui writes them: "up", "down", "pageup".
    pub fn claim_keys(&mut self, keys: &[&'static str]) {
        self.claimed.extend_from_slice(keys);
    }

    /// `DefaultCaret`: a move shows the caret and starts its blink over.
    fn show_caret(&mut self, cx: &mut Context<Self>) {
        self.reveal = true;
        self.magic_x = None;
        self.caret_visible = true;
        self.blink_epoch += 1;
        self.blinking = false;
        cx.notify();
    }

    /// Starts the caret blinking (`DefaultCaret.flasher`): its phase flips every `BLINK_RATE`
    /// while the field has the focus, until a move starts it over.
    fn start_blink(&mut self, cx: &mut Context<Self>) {
        self.blinking = true;
        let epoch = self.blink_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_RATE).await;
                let alive = this
                    .update(cx, |this, cx| {
                        if this.blink_epoch != epoch || !this.blinking {
                            return false;
                        }
                        this.caret_visible = !this.caret_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// A key of the field's input map (`TextField.focusInputMap`), as `DefaultEditorKit` and
    /// Aqua's actions do it.
    fn on_key(&mut self, key: &TextFieldKey, window: &mut Window, cx: &mut Context<Self>) {
        // In a text of several lines the owner still takes those that aren't moves in it, such as a history's.
        let is_move = !key.key.starts_with("alt-");
        if (self.line_count() == 1 || !is_move) && self.claimed.iter().any(|claimed| *claimed == key.key.as_ref()) {
            cx.propagate();
            return;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selection();
        let has_selection = start != end;
        let len = self.len();
        let action = match key.action.as_ref() {
            action if self.is_password => match action {
                // `PasswordField.focusInputMap`: Basic's goes to the ends where a field's goes by words, Aqua's has nothing there.
                "caret-previous-word" | "caret-next-word" | "selection-previous-word" | "selection-next-word"
                    if cfg!(target_os = "macos") =>
                {
                    "none"
                }
                "caret-previous-word" => "caret-begin-line",
                "caret-next-word" => "caret-end-line",
                "selection-previous-word" => "selection-begin-line",
                "selection-next-word" => "selection-end-line",
                "delete-previous-word" | "delete-next-word" | "undo" | "redo" => "none",
                // `JPasswordField.copy`, `cut`.
                "copy-to-clipboard" | "cut-to-clipboard" => "none",
                action => action,
            },
            action => action,
        };
        match action {
            // A text area's Up and Down (`TextArea.focusInputMap`).
            action
                if self.multiline
                    && (matches!(key.key.as_ref(), "up" | "down" | "shift-up" | "shift-down")
                        || matches!(action, "caret-up" | "caret-down")) =>
            {
                self.move_line(key.key.ends_with("down") || action == "caret-down", key.key.starts_with("shift"), cx);
                return;
            }
            _ if self.multiline && matches!(key.key.as_ref(), "pageup" | "pagedown" | "shift-pageup" | "shift-pagedown") => {
                self.move_page(key.key.ends_with("down"), key.key.starts_with("shift"), cx);
                return;
            }
            // A field of one line has no such keys: they scroll the pane around it.
            _ if key.key.ends_with("pageup") || key.key.ends_with("pagedown") => return cx.propagate(),
            "insert-tab" => self.replace(start, end, "\t", cx),
            "insert-break" => self.insert_break(cx),
            "focus-next" => {
                window.focus_next(cx);
                return;
            }
            "select-all" => self.select_all(cx),
            // `TextTransferHandler.getSourceActions`.
            "cut-to-clipboard" if self.read_only => {}
            "copy-to-clipboard" | "cut-to-clipboard" if has_selection => {
                let text: String = chars[start..end].iter().collect();
                crate::clipboard::write(text, cx);
                if action == "cut-to-clipboard" {
                    self.replace(start, end, "", cx);
                }
            }
            "paste-from-clipboard" => {
                if let Some(text) = crate::clipboard::read(cx) {
                    self.replace(start, end, &text, cx);
                }
            }
            // `DeletePrevCharAction` and `DeleteNextCharAction`: the selection, or a character.
            "delete-previous" if has_selection => self.replace(start, end, "", cx),
            "delete-previous" if self.caret > 0 => self.replace(self.caret - 1, self.caret, "", cx),
            "delete-next" if has_selection => self.replace(start, end, "", cx),
            "delete-next" if self.caret < len => self.replace(self.caret, self.caret + 1, "", cx),
            // `DeleteWordAction`: from the selection's start to the word boundary before or after.
            "delete-previous-word" | "delete-next-word" => {
                let row_at = |index| self.row_at(index);
                let (from, to) = self.moves(&chars, &row_at, cx).word_to_delete(start, action == "delete-next-word");
                if from < to {
                    self.remove(from, to, cx);
                }
            }
            "undo" => self.undo(cx),
            "redo" => self.redo(cx),
            action => {
                let row_at = |index| self.row_at(index);
                let moved = self.moves(&chars, &row_at, cx).by_key(action);
                if let Some((target, extend)) = moved {
                    self.move_to(target, extend, cx);
                }
            }
        }
        self.show_caret(cx);
    }

    /// The moves in the field's text, which is `chars`.
    fn moves<'a>(&self, chars: &'a [char], row_at: &'a dyn Fn(usize) -> (usize, usize), cx: &App) -> Moves<'a> {
        Moves {
            chars,
            caret: self.caret,
            selection: self.selection(),
            row_at,
            words: WordSettings::get(cx),
            one_line: false,
            in_field: true,
        }
    }

    /// `UndoManager.undo`: the last change taken back. `DefaultCaret` puts the caret after text an
    /// undo or redo inserts, and where text it removes was (`UndoRedoDocumentEvent`).
    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.undo.pop() {
            self.apply(&edit, true, cx);
            self.redo.push(edit);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.redo.pop() {
            self.apply(&edit, false, cx);
            self.undo.push(edit);
        }
    }

    /// Makes `edit` again, or takes it back with `inverse`.
    fn apply(&mut self, edit: &Edit, inverse: bool, cx: &mut Context<Self>) {
        let (offset, text, insert) = match edit {
            Edit::Insert { offset, text } => (*offset, text, !inverse),
            Edit::Remove { offset, text } => (*offset, text, inverse),
        };
        let start = self.byte(offset);
        if insert {
            self.text.insert_str(start, text);
            self.caret = offset + text.chars().count();
        } else {
            let end = self.byte(offset + text.chars().count());
            self.text.replace_range(start..end, "");
            self.caret = offset;
        }
        self.anchor = None;
        self.edited = true;
        self.show_caret(cx);
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    fn move_to(&mut self, target: usize, extend: bool, cx: &mut Context<Self>) {
        if extend {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = target.min(self.len());
        self.show_caret(cx);
        cx.notify();
    }

    /// The keymap's editor actions that work in text components (`TextComponentEditorAction`,
    /// through `TextComponentEditorImpl`), which take their keys before the field's input map:
    /// word moves and deletes by the editor's rules (`EditorActionUtil`), line and text ends
    /// (one line here), Backspace, Delete Line, Cut Line End, Toggle Case, and Select All, Copy,
    /// Cut and Paste, which take the whole line without a selection (as the editor's handlers do);
    /// and undo and redo. Other actions go on to the field's input map and the owner.
    pub fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        let chars: Vec<char> = self.text.chars().collect();
        let len = chars.len();
        let (start, end) = self.selection();
        let has_selection = start != end;
        let (line_start, line_end) = self.line_at(self.caret);
        let row_at = |_| (line_start, line_end);
        let moves = self.moves(&chars, &row_at, cx);
        match action.id.as_ref() {
            // Not out of a password field, nor by its owner's.
            "$Copy"
            | "$Cut"
            | "EditorCutLineEnd"
            | "EditorCutLineBackward"
            | "$Undo"
            | "$Redo"
            | "EditorKillRegion"
            | "EditorKillRingSave"
            | "EditorKillToWordStart"
            | "EditorKillToWordEnd"
                if self.is_password => {}
            // `EditorWriteActionHandler`: nor, but for a copy, where the text can't be changed.
            "$Cut"
            | "EditorCutLineEnd"
            | "EditorCutLineBackward"
            | "EditorKillToWordStart"
            | "EditorKillToWordEnd"
            | "EditorDeleteLine"
            | "EditorJoinLines"
            | "EditorToggleCase"
                if self.read_only => {}
            // `NextPrevWordHandler`, for `EditorUtil.isPasswordEditor`.
            id @ ("EditorNextWord" | "EditorNextWordWithSelection") if self.is_password => self.move_to(len, id.ends_with("Selection"), cx),
            id @ ("EditorPreviousWord" | "EditorPreviousWordWithSelection") if self.is_password => {
                self.move_to(0, id.ends_with("Selection"), cx)
            }
            id @ ("EditorUp" | "EditorDown" | "EditorUpWithSelection" | "EditorDownWithSelection") if self.line_count() > 1 => {
                self.move_line(id.starts_with("EditorDown"), id.ends_with("Selection"), cx);
                return;
            }
            id @ ("EditorPageUp" | "EditorPageDown" | "EditorPageUpWithSelection" | "EditorPageDownWithSelection") if self.multiline => {
                self.move_page(id.starts_with("EditorPageDown"), id.ends_with("Selection"), cx);
                return;
            }
            "EditorEscape" if self.escape(cx) => {}
            "$SelectAll" => self.set_selection(0, len, cx),
            // `selectEntireLines`: with their line breaks, and the caret after the last one.
            "EditorSelectLine" => {
                let to = (moves.line_at(end).1 + 1).min(len);
                self.select_range(moves.line_at(start).0, to, cx);
            }
            // `SelectLineAction`: then the caret goes to the start of the line that it is in, which is the next one if there is one.
            "EditorSelectSingleLineAtCaret" => {
                self.set_selection(line_start, (line_end + 1).min(len), cx);
                if line_end == len {
                    self.select_range(len, line_start, cx);
                }
            }
            "EditorHungryBackSpace" if self.caret == 0 => {}
            "EditorHungryBackSpace" if let Some((from, to)) = moves.blanks_before() => self.replace(from, to, "", cx),
            "EditorBackSpace" | "EditorHungryBackSpace" if has_selection => self.replace(start, end, "", cx),
            "EditorBackSpace" | "EditorHungryBackSpace" => {
                if self.caret > 0 {
                    self.replace(self.caret - 1, self.caret, "", cx);
                }
            }
            id if id.starts_with("EditorDeleteToWord") => {
                let other_humps = id.ends_with("InDifferentHumpsMode");
                let (from, to) = match id.starts_with("EditorDeleteToWordStart") {
                    _ if has_selection => (start, end),
                    true => moves.to_word_start(other_humps),
                    false => moves.to_word_end(other_humps),
                };
                if to > from {
                    self.replace(from, to, "", cx);
                }
            }
            // `KillRingUtil`: a field's cuts don't join, as each action has a document of its own (`TextComponentDocument`).
            id if id.starts_with("EditorKill") => {
                let (from, to) = match id {
                    "EditorKillToWordStart" | "EditorKillToWordEnd" => moves.to_kill(id == "EditorKillToWordEnd"),
                    _ => (start, end),
                };
                if to > from {
                    crate::clipboard::write(chars[from..to].iter().collect::<String>(), cx);
                    if id != "EditorKillRingSave" {
                        self.remove(from, to, cx);
                    }
                }
            }
            "EditorSelectWord" if self.is_password => self.select_range(0, len, cx),
            "EditorSelectWord" => {
                if let Some((anchor, caret)) = moves.extended_selection() {
                    self.select_range(anchor, caret, cx);
                }
            }
            // The caret stays in its column, and in a line that is shorter gets into the next one
            // (`TextComponentEditorImpl.logicalPositionToOffset`).
            "EditorDeleteLine" => {
                let ((from, to), column) = (moves.lines_to_delete(), self.caret - line_start);
                self.replace(from, to, "", cx);
                let chars: Vec<char> = self.text.chars().collect();
                let start = chars[..from].iter().rposition(|ch| *ch == '\n').map_or(0, |at| at + 1);
                self.caret = (start + column).min(chars.len());
            }
            id @ ("EditorDeleteToLineStart" | "EditorDeleteToLineEnd") => {
                let (from, to) = moves.to_line_edge(id == "EditorDeleteToLineStart");
                self.replace(from, to, "", cx);
            }
            id @ ("EditorCutLineEnd" | "EditorCutLineBackward") => {
                let (from, to) = if id == "EditorCutLineEnd" { moves.to_cut_forward() } else { moves.to_cut_backward() };
                if to > from {
                    crate::clipboard::write(chars[from..to].iter().collect::<String>(), cx);
                    self.remove(from, to, cx);
                }
            }
            // `JoinLinesAction`: a blank for each line break and the blanks after it.
            "EditorJoinLines" => {
                let (count, first) = moves.to_join();
                for _ in 0..count {
                    let chars: Vec<char> = self.text.chars().collect();
                    let Some(from) = chars[first..].iter().position(|ch| *ch == '\n').map(|at| first + at) else { break };
                    let blanks = chars[from + 1..].iter().take_while(|ch| matches!(ch, ' ' | '\t')).count();
                    self.replace_keeping(from, from + 1 + blanks, " ", cx);
                }
                match self.anchor.filter(|_| has_selection) {
                    Some(anchor) => (self.anchor, self.caret) = (Some(anchor.min(self.caret)), anchor.max(self.caret)),
                    None if !has_selection && first < len => (self.anchor, self.caret) = (None, first + 1),
                    None => {}
                }
            }
            // `ToggleCaseAction`: the selection, or what Extend Selection takes, selected after.
            "EditorToggleCase" => {
                let (anchor, caret) = match self.anchor {
                    Some(anchor) if has_selection => (anchor, self.caret),
                    _ => moves.extended_selection().unwrap_or((self.caret, self.caret)),
                };
                let (from, to) = (anchor.min(caret), anchor.max(caret));
                if to > from {
                    let text: String = chars[from..to].iter().collect();
                    let lower = text.to_lowercase();
                    let toggled = if lower == text { text.to_uppercase() } else { lower };
                    self.replace(from, to, &toggled, cx);
                    let end = from + toggled.chars().count();
                    self.select_range(if anchor < caret { from } else { end }, if anchor < caret { end } else { from }, cx);
                }
            }
            // Without a selection the editor's copy and cut take the caret's line.
            "$Copy" | "$Cut" => {
                let (from, to) = if has_selection { (start, end) } else { (line_start, (line_end + 1).min(len)) };
                if to > from {
                    crate::clipboard::write(chars[from..to].iter().collect::<String>(), cx);
                    if action.id.as_ref() == "$Cut" {
                        self.replace(from, to, "", cx);
                    }
                }
            }
            "$Paste" => {
                if let Some(text) = crate::clipboard::read(cx) {
                    self.replace(start, end, &text, cx);
                }
            }
            "$Undo" => self.undo(cx),
            "$Redo" => self.redo(cx),
            id => {
                let Some((target, extend)) = moves.by_action(id) else {
                    cx.propagate();
                    return;
                };
                self.move_to(target, extend, cx);
            }
        }
        self.show_caret(cx);
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = &self.layout else { return self.caret };
        let row = ((position.y - layout.bounds.origin.y - self.insets.top + self.scroll_y) / layout.line_height).floor().max(0.) as usize;
        let row = &layout.rows[row.min(layout.rows.len() - 1)];
        self.character(row.closest(position.x - layout.bounds.origin.x + self.scroll_x))
    }

    /// Removes a part of the text; what is selected stays so, but for that part.
    fn remove(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.replace_keeping(from, to, "", cx);
    }

    /// Puts a text in the place of another, both ends of the selection moving with the text around them (`DefaultCaret`'s
    /// `removeUpdate` and `insertUpdate`).
    fn replace_keeping(&mut self, from: usize, to: usize, text: &str, cx: &mut Context<Self>) {
        let added = text.chars().count();
        let moved = |at: usize| {
            let at = if at >= to { at - (to - from) } else { at.min(from) };
            if at >= from { at + added } else { at }
        };
        let (anchor, caret) = (self.anchor.map(moved), moved(self.caret));
        self.replace(from, to, text, cx);
        if !self.read_only {
            (self.anchor, self.caret) = (anchor.filter(|anchor| *anchor != caret), caret);
        }
    }

    /// `TextComponentSelectionModel.setSelection`: the caret is at the end, or stays at the start if it was there.
    fn set_selection(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let (anchor, caret) = if self.caret == from { (to, from) } else { (from, to) };
        self.select_range(anchor, caret, cx);
    }

    /// Puts the caret where the mouse was pressed once the field shows, for a cell's editor that the press opened
    /// (`BasicTableUI.repostEvent`).
    pub fn press_when_shown(&mut self, position: Point<Pixels>) {
        self.pressed = Some(position);
    }

    /// Puts a text in the place of the characters from `start` to `end`, the caret after it.
    pub fn replace_range(&mut self, start: usize, end: usize, text: &str, cx: &mut Context<Self>) {
        self.replace(start, end, text, cx);
    }

    /// Types a text at the caret.
    pub fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let (start, end) = self.selection();
        self.replace(start, end, text, cx);
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let index = self.index_at(event.position);
        // `DefaultCaret`: a press puts the caret there (shift extends the selection), a second
        // selects the word there (`selectWord`), a third the line (`selectLine`). Dragged on, it selects from there.
        let chars: Vec<char> = self.text.chars().collect();
        let selected = match event.click_count {
            // `BasicPasswordFieldUI.installKeyboardActions` has `select-line` for this too.
            2 if self.is_password => Some(((0, chars.len()), 0)),
            presses => selected_by_presses(&chars, index, presses, self.row_at(index)),
        };
        let from = match selected {
            Some(((start, end), from)) => {
                self.anchor = Some(start);
                self.caret = end;
                self.show_caret(cx);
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

    /// `DefaultCaret.updateSystemSelection`: what is selected in the field with the focus can be pasted with the middle button.
    fn share_selection(&mut self, cx: &mut Context<Self>) {
        let (start, end) = self.selection();
        if start < end && self.shared != (start, end) && !self.is_password {
            let text = self.text.chars().skip(start).take(end - start).collect();
            // Drawing is no time to change what others may show.
            cx.defer(move |cx| system_selection::write(text, cx));
        }
        self.shared = (start, end);
    }

    /// `DefaultCaret.mouseClicked` with the middle button: puts the caret there, and what is selected anywhere after it.
    fn paste_selection(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.middle_pressed)
            && !self.read_only
            && let Some(text) = system_selection::read(cx)
        {
            let index = self.index_at(event.position);
            self.replace(index, index, &text, cx);
        }
    }

    /// Lets text that is dragged be dropped on `element`: the field, or a component around it such as its border.
    pub fn takes_drops<E: InteractiveElement>(field: &Entity<Self>, element: E) -> E {
        let (over, dropped) = (field.downgrade(), field.downgrade());
        element.on_mouse_move(move |event, _, cx| _ = over.update(cx, |field, cx| field.text_dragged_over(event.position, cx))).on_mouse_up(
            MouseButton::Left,
            move |event, window, cx| {
                dropped.update(cx, |field, cx| field.drop_text(event, window, cx)).ok();
            },
        )
    }

    /// `JTextComponent.setDropLocation`: the caret goes where the text would.
    fn text_dragged_over(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.enabled || self.read_only || text_drag::dragged(cx).is_none() {
            return;
        }
        let this = cx.weak_entity();
        text_drag::is_over(cx.entity_id(), move |cx| _ = this.update(cx, Self::drag_left), cx);
        let index = self.index_at(position);
        if self.dragged_over.is_none() {
            self.dragged_over = Some((self.caret, self.anchor));
        } else if index == self.caret {
            return;
        }
        self.move_to(index, false, cx);
    }

    /// The dragged text is elsewhere, or nowhere anymore: what was selected is again.
    fn drag_left(&mut self, cx: &mut Context<Self>) {
        if let Some((caret, anchor)) = self.dragged_over.take() {
            self.move_to(caret, false, cx);
            self.anchor = anchor;
        }
    }

    /// The text goes to where it was dropped, selected, and the focus with it.
    fn drop_text(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled || self.read_only {
            return;
        }
        let Some(drag) = text_drag::take(cx) else { return };
        self.dragged_over = None;
        let index = self.index_at(event.position);
        self.replace(index, index, &drag.text, cx);
        self.anchor = Some(index.min(self.caret));
        window.focus(&self.focus_handle, cx);
        if drag.moves(event.modifiers) {
            window.defer(cx, move |window, cx| (drag.remove)(window, cx));
        }
    }

    /// Escape takes the text away while there is one, as in every search field (`SearchTextField.toClearTextOnEscape`).
    pub fn clear_on_escape(&mut self) {
        self.clears_on_escape = true;
    }

    /// `ClearTextAction`. Returns whether there was something to clear.
    fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let clears = self.clears_on_escape && !self.read_only && !self.text.is_empty();
        if clears {
            self.set_text("", cx);
        }
        clears
    }

    /// Whether a press at `position` is on the field itself.
    pub fn covers(&self, position: Point<Pixels>) -> bool {
        self.area.contains(&position)
    }

    /// A press on the component around the field's text, such as its border, which goes to the character next to it. Nothing for one on
    /// the text itself, which that has taken, and in a field that is turned off.
    pub fn press(field: &Entity<Self>, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        let read = field.read(cx);
        if read.enabled && !read.covers(event.position) {
            // GPUI would give the focus to a component around it.
            window.prevent_default();
            field.update(cx, |field, cx| field.on_mouse_down(event, window, cx));
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let is_inside = self.covers(event.position);
        if !is_inside {
            self.drag_left(cx);
        }
        let Some((drag, _)) = &mut self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        } else if drag.at != event.position {
            drag.move_to(event.position, is_inside, Self::select_dragged, cx);
            self.select_dragged(cx);
        }
    }

    /// `MouseDragAwareCaret.mouseDragged`.
    fn select_dragged(&mut self, cx: &mut Context<Self>) {
        let Some((at, from)) = self.drag.as_ref().map(|(drag, from)| (drag.at, *from)) else { return };
        // `MouseDragSelectionEventHandler`: above a text of one line it selects to the start, and below to the end.
        let is_line = !self.multiline || (self.wrap == LineWrap::None && self.line_count() == 1);
        let index = match self.area {
            area if is_line && !cfg!(windows) && at.y < area.top() => 0,
            area if is_line && !cfg!(windows) && at.y > area.bottom() => self.len(),
            _ => self.index_at(at),
        };
        if index != self.caret || self.anchor != Some(from) {
            self.anchor = Some(from);
            self.move_to(index, true, cx);
        }
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut style = self.style.clone().unwrap_or_else(|| TextFieldStyle {
            font: crate::fonts::ui_font(&theme.ui_font_family),
            font_size: theme.ui_font_size,
            color: theme.color_or("TextField.foreground", 0xDFE1E5),
            // An editor's placeholder (`EditorPainter.paintPlaceholderText`) and a field's empty
            // text (`StatusText`'s grayed attributes) both take the info color.
            placeholder_color: theme.color_or("Component.infoForeground", 0x73767C),
            selection: theme.color_or("TextField.selectionBackground", 0x2E436E),
            caret: theme.color_or("TextField.caretForeground", 0xCED0D6),
            top_aligned: false,
            placeholder: PlaceholderShows::Always,
        });
        if !self.enabled {
            style.color = self.disabled_color.unwrap_or_else(|| theme.color_or("TextField.inactiveForeground", 0x6F737A));
        }
        use gpui::prelude::FluentBuilder as _;
        let enabled = self.enabled;
        let focused = enabled && self.has_focus(window);
        let entity = cx.entity();
        let text = self.shown().into_owned();
        let placeholder = self.placeholder.clone();
        let (start, end) = self.selection();
        let (start_byte, end_byte, caret_byte) = (self.shown_byte(start), self.shown_byte(end), self.shown_byte(self.caret));
        let scroll_x = self.scroll_x;
        let (insets, wrap) = (self.insets, self.wrap);
        let ranges = self.bars.as_ref().map(|bars| [bars[0].read(cx).range(), bars[1].read(cx).range()]);
        let (multiline, scroll_y, reveal) = (self.multiline, self.scroll_y, std::mem::take(&mut self.reveal));
        let caret_moved = reveal || self.painted_caret != Some(self.caret);
        // The press that opened a cell's editor lands on its text as it is before any scrolling.
        let awaits_press = self.pressed.is_some();
        let align = self.align;
        let (empty_text, echo) = (self.empty_text, self.echo);
        let fixed_baseline = self.baseline;
        // `StatusText.DEFAULT_ATTRIBUTES`: grayed (`NamedColorUtil.getInactiveTextColor`).
        let empty_text_color = theme.color_or("Component.infoForeground", 0x73767C);
        let focus_handle = self.focus_handle.clone();
        // The caret blinks while the field has the focus, except in one that can't be typed into (`DefaultCaret.focusGained`).
        let shows_caret = focused || self.dragged_over.is_some();
        let blinks = shows_caret && !self.read_only;
        if blinks && !self.blinking {
            self.start_blink(cx);
        } else if !blinks && self.blinking {
            self.blinking = false;
            self.caret_visible = true;
            self.blink_epoch += 1;
        }
        if focused && system_selection::EXISTS {
            self.share_selection(cx);
        }
        let caret_visible = self.caret_visible;
        let caret_hidden = self.caret_hidden;
        let left_margin = self.left_margin;
        // The runtime's own look for a text that can't be typed into.
        style.caret = if self.read_only { style.caret.opacity(READ_ONLY_CARET) } else { style.caret };
        let marked = self.marked.map(|(start, end)| (self.shown_byte(start), self.shown_byte(end)));
        // The keymap's editor actions ("Editor") come before the field's input map ("TextField"),
        // as `IdeKeyEventDispatcher` takes a key for an enabled action first.
        let mut context = gpui::KeyContext::default();
        let contexts = [
            (KEY_CONTEXT, true),
            (AREA_KEY_CONTEXT, self.multiline),
            (TABS_KEY_CONTEXT, self.multiline && self.takes_tabs && !self.read_only),
            (BREAKS_KEY_CONTEXT, self.multiline && self.takes_breaks),
        ];
        contexts.into_iter().filter(|(_, applies)| *applies).for_each(|(name, _)| context.add(name));
        div().size_full().when(enabled, |outer| outer.key_context(context)).child(
            div()
                .id("text-field")
                .size_full()
                .overflow_hidden()
                .when(enabled, |field| {
                    text_drag::takes_external(Self::takes_drops(&cx.entity(), field))
                        .key_context("Editor")
                        .track_focus(&self.focus_handle)
                        // `BasicTextUI`: the text cursor.
                        .cursor(CursorStyle::IBeam)
                        .on_action(cx.listener(Self::on_key))
                        .on_action(cx.listener(Self::perform))
                        // Where no keymap has the action.
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            let stroke = &event.keystroke;
                            if stroke.key == "escape" && !stroke.modifiers.modified() && this.escape(cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                        .when(system_selection::EXISTS, |field| {
                            field
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener(|this, _, window, _| {
                                        window.prevent_default();
                                        this.middle_pressed = true;
                                    }),
                                )
                                .on_mouse_up(MouseButton::Middle, cx.listener(Self::paste_selection))
                                .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, _, _, _| this.middle_pressed = false))
                        })
                        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                            let row = this.layout.as_ref().map_or(px(16.), |layout| layout.line_height);
                            let Some([vertical, horizontal]) = this.bars.as_ref() else { return };
                            let most = |bar: &Entity<Scrollbar>| bar.read(cx).range().get().max_offset();
                            let most = point(most(horizontal), most(vertical));
                            let page = this.layout.as_ref().map_or_else(Default::default, |layout| layout.bounds.size);
                            let delta = event.delta.pixel_delta(row, page);
                            let kept = this.latching.keep(delta, most.map(|most| most > px(0.)), cx.background_executor().now());
                            let ignored = kept != delta;
                            let delta = kept;
                            let x = (this.scroll_x - delta.x).clamp(px(0.), most.x);
                            let y = (this.scroll_y - delta.y).clamp(px(0.), most.y);
                            // One with nothing more to show leaves the wheel to the pane around it (`JBScrollPane`).
                            let moved = (x, y) != (this.scroll_x, this.scroll_y);
                            if moved || ignored && delta == Point::default() {
                                cx.stop_propagation();
                            }
                            if moved {
                                (this.scroll_x, this.scroll_y) = (x, y);
                                cx.notify();
                            }
                        }))
                        .child(crate::mouse_drag::track_drag(cx.entity(), Self::on_mouse_move, |this, _, _, _| this.drag = None))
                })
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            if enabled {
                                crate::ide_scale::handle_input(window, &focus_handle, ElementInputHandler::new(bounds, entity.clone()), cx);
                            }
                            let family = style.font.family.clone();
                            let metrics = FontMetrics::new(&family, style.font_size, style.font.weight, cx);
                            let show_placeholder = text.is_empty()
                                && match style.placeholder {
                                    PlaceholderShows::Always => true,
                                    PlaceholderShows::Focused => focused,
                                    PlaceholderShows::Unfocused => !focused,
                                };
                            let shown = if !text.is_empty() {
                                text.clone()
                            } else if show_placeholder {
                                placeholder.to_string()
                            } else {
                                String::new()
                            };
                            let color = match (text.is_empty(), empty_text) {
                                (false, _) => style.color,
                                (true, true) => empty_text_color,
                                (true, false) => style.placeholder_color,
                            };
                            let run = |len: usize, underline: Option<UnderlineStyle>| TextRun {
                                len,
                                font: style.font.clone(),
                                color,
                                background_color: None,
                                underline,
                                strikethrough: None,
                            };
                            // Text being composed is underlined (the input method's highlight).
                            let marked = marked.filter(|_| !text.is_empty());
                            let shape = |range: Range<usize>| {
                                let part = &shown[range.clone()];
                                let clamp = |byte: usize| byte.clamp(range.start, range.end) - range.start;
                                let (from, to) = marked.map_or((0, 0), |(from, to)| (clamp(from), clamp(to)));
                                let underline = UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false };
                                let runs = if from < to {
                                    vec![run(from, None), run(to - from, Some(underline)), run(part.len() - to, None)]
                                } else {
                                    vec![run(part.len(), None)]
                                };
                                let runs: Vec<_> = runs.into_iter().filter(|run| run.len > 0 || part.is_empty()).collect();
                                window.text_system().shape_line(part.to_owned().into(), style.font_size, &runs, None)
                            };
                            let advance = |character: char| {
                                java_advances_width(character.encode_utf8(&mut [0; 4]), &style.font, style.font_size, window)
                            };
                            let echo = echo.filter(|_| !text.is_empty()).map(|echo| echo_width(echo, &style.font, style.font_size, window));
                            let rows = Rows { text: &shown, shape: &shape, advance: &advance, tab: advance('m') * TAB_SIZE, echo };
                            let lines = match multiline && !text.is_empty() {
                                // A pixel stays free for the caret.
                                true => rows.wrapped(wrap, bounds.size.width - insets.left - insets.right - px(1.)),
                                false => rows.lines(multiline),
                            };
                            let widest = lines.iter().map(|row| row.width).fold(px(0.), Pixels::max);
                            let caret_line = row_of(&lines, caret_byte);
                            let height = f32::from(bounds.size.height) as i32;
                            let baseline = match fixed_baseline {
                                Some(baseline) => baseline,
                                None if style.top_aligned => metrics.ascent,
                                None => metrics.field_baseline(height),
                            };
                            let top = bounds.origin.y + metrics.top_for_baseline(baseline);
                            // The line's rectangle (`modelToView`), at whole pixels: the baseline
                            // less the rounded ascent, not the glyphs' exact one.
                            let line_top = bounds.origin.y + px((baseline - metrics.ascent) as f32);
                            // What the text and the caret after it leave of the width goes before them, or half of it.
                            let slack = (bounds.size.width - widest - px(1.)).max(px(0.));
                            let align = match align {
                                HorizontalAlignment::Leading => px(0.),
                                HorizontalAlignment::Center => px((f32::from(slack) / 2.).floor()),
                                HorizontalAlignment::Right => slack,
                            };
                            // The view scrolls to keep the caret, a pixel wide, in it
                            // (`JTextField.scrollRectToVisible` through its visibility model), and no
                            // further than the text needs.
                            let caret_x = if text.is_empty() { px(0.) } else { lines[caret_line].x(caret_byte) };
                            // As wide as `JBTextArea.getPreferredSize` has it, the insets included, or the caret needs.
                            let text_width = match wrap {
                                LineWrap::None => (widest.round() + insets.left + insets.right).max(widest + px(1.)),
                                LineWrap::Words | LineWrap::Anywhere => bounds.size.width,
                            };
                            let mut scroll_x = match multiline {
                                true => scroll_x.min((text_width - bounds.size.width).max(px(0.))).max(px(0.)),
                                false => kept_scroll(scroll_x, widest, bounds.size.width),
                            };
                            if awaits_press || multiline && !reveal || !multiline && !caret_moved {
                            } else if multiline {
                                // `JViewport.scrollRectToVisible`, the caret's rectangle rounded out.
                                let caret = insets.left + caret_x;
                                scroll_x = scroll_x.max((caret + px(1.)).ceil() - bounds.size.width).min(caret.floor()).max(px(0.));
                            } else {
                                let margin = left_margin.unwrap_or(px(0.));
                                scroll_x = scroll_to_caret(scroll_x, caret_x, widest, bounds.size.width, margin);
                            }
                            // `modelToView` gives the caret's rectangle in whole pixels.
                            let caret_x = caret_x.floor();
                            let x = bounds.origin.x + insets.left + align - scroll_x;
                            // The rows below each other, `JTextArea.getRowHeight` apart, scrolled to the caret's after
                            // it moved.
                            let row_height = px(metrics.height as f32);
                            let mut scroll_y = scroll_y;
                            if reveal {
                                let row = insets.top + row_height * caret_line as f32;
                                scroll_y = scroll_y.min(row).max(row + row_height - bounds.size.height);
                            }
                            let content = insets.top + row_height * lines.len() as f32 + insets.bottom;
                            let last = (content - bounds.size.height).max(px(0.));
                            let scroll_y = if lines.len() > 1 { scroll_y.clamp(px(0.), last) } else { px(0.) };
                            let (top, line_top) = (top + insets.top - scroll_y, line_top + insets.top - scroll_y);
                            let scrolls = [content > bounds.size.height, text_width > bounds.size.width];
                            if let Some([vertical, horizontal]) = &ranges {
                                vertical.set(ScrollRange { content, viewport: bounds.size.height, offset: scroll_y });
                                horizontal.set(ScrollRange { content: text_width, viewport: bounds.size.width, offset: scroll_x });
                            }
                            if focused && start_byte != end_byte && !text.is_empty() {
                                // `FieldView.modelToView`: the line's rectangle, as tall as the font
                                // (`FontMetrics.getHeight`, with its leading).
                                for (index, row) in lines.iter().enumerate() {
                                    // `DefaultHighlighter.paintLayeredHighlights`: a line break selected on its own doesn't show.
                                    let begins = row.start < start_byte && row.end() > start_byte;
                                    if !begins && !(start_byte..end_byte).contains(&row.start) {
                                        continue;
                                    }
                                    // Each row's text and a caret after it, rounded out (`DefaultHighlightPainter.paintLayer`), also
                                    // where the line break is selected too.
                                    let (x0, x1) = (row.x(start_byte).floor(), (row.x(end_byte) + px(1.)).ceil());
                                    window.paint_quad(fill(
                                        Bounds::new(point(x + x0, line_top + row_height * index as f32), size(x1 - x0, row_height)),
                                        style.selection,
                                    ));
                                }
                            }
                            if empty_text && text.is_empty() && !style.top_aligned {
                                // Darcula's margin (2) less the colored component's ipad (1) on each
                                // side, and the colored component's 1 pixel text border.
                                let baseline = 1 + metrics.colored_component_baseline(height - 2);
                                let origin = point(x + px(1.), bounds.origin.y + metrics.top_for_baseline(baseline));
                                // `TextComponentEmptyText.getTextComponentBound`: the text area
                                // widened by the colored component's ipad (2 at each side), which
                                // clips the text.
                                const IPAD_X: f32 = 2.;
                                let clip = Bounds::new(
                                    point(bounds.origin.x - px(IPAD_X), bounds.origin.y),
                                    size(bounds.size.width + px(2. * IPAD_X), bounds.size.height),
                                );
                                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                                    lines[0].paint(origin, metrics.line_height(), window, cx);
                                });
                            } else if show_placeholder && style.top_aligned {
                                // A text area's empty text (`StatusText`) is a colored component's,
                                // its text border a pixel below the first line's top.
                                lines[0].paint(point(x, top + px(1.)), metrics.line_height(), window, cx);
                            } else {
                                // Those in view.
                                let rows = lines.iter().enumerate().map(|(index, row)| (top + row_height * index as f32, row));
                                let (from, to) = (bounds.top() - row_height, bounds.bottom() + row_height);
                                for (top, row) in rows.filter(|(top, _)| *top > from && *top < to) {
                                    row.paint(point(x, top), metrics.line_height(), window, cx);
                                }
                            }
                            if shows_caret && caret_visible && !caret_hidden {
                                // `DefaultCaret.paint`: the line's rectangle from `modelToView`, as tall
                                // as the font (`FontMetrics.getHeight`), a pixel wide.
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(x + caret_x, line_top + row_height * caret_line as f32),
                                        size(px(1.), px(metrics.height as f32)),
                                    ),
                                    style.caret,
                                ));
                            }
                            let text_bounds = Bounds::new(point(bounds.origin.x + insets.left + align, bounds.origin.y), bounds.size);
                            let layout = (!text.is_empty()).then_some(Layout { bounds: text_bounds, rows: lines, line_height: row_height });
                            entity.update(cx, |this, cx| {
                                this.layout = layout;
                                (this.painted, this.area) = (text_bounds, bounds);
                                this.scroll_x = scroll_x;
                                this.scroll_y = scroll_y;
                                this.painted_caret = (!awaits_press).then_some(this.caret);
                                if std::mem::replace(&mut this.scrolls, scrolls) != scrolls && this.multiline {
                                    cx.notify();
                                }
                                if let Some(position) = this.pressed.take() {
                                    this.move_to(this.index_at(position), false, cx);
                                }
                            });
                        },
                    )
                    .size_full(),
                ),
        )
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let start = utf16_to_char(&self.text, range.start);
        let end = utf16_to_char(&self.text, range.end);
        *adjusted = Some(char_to_utf16(&self.text, start)..char_to_utf16(&self.text, end));
        Some(self.shown().chars().skip(start).take(end - start).collect())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let (start, end) = self.selection();
        Some(UTF16Selection {
            range: char_to_utf16(&self.text, start)..char_to_utf16(&self.text, end),
            reversed: self.caret < self.anchor.unwrap_or(self.caret),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.map(|(start, end)| char_to_utf16(&self.text, start)..char_to_utf16(&self.text, end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        // `DefaultKeyTypedAction`: a key that types a control character, such as Shift Enter, adds nothing.
        if range.is_none() && text.chars().count() == 1 && text.contains(char::is_control) {
            return;
        }
        let (start, end) = match range {
            Some(range) => (utf16_to_char(&self.text, range.start), utf16_to_char(&self.text, range.end)),
            None => self.marked.unwrap_or_else(|| self.selection()),
        };
        self.marked = None;
        self.replace(start, end, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (start, end) = match range {
            Some(range) => (utf16_to_char(&self.text, range.start), utf16_to_char(&self.text, range.end)),
            None => self.marked.unwrap_or_else(|| self.selection()),
        };
        self.replace(start, end, new_text, cx);
        let length = new_text.chars().count();
        self.marked = (length > 0).then_some((start, start + length));
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let byte = self.shown_byte(utf16_to_char(&self.text, range.start));
        let row = layout.row_of(byte);
        let x = element_bounds.origin.x + self.insets.left + layout.rows[row].x(byte) - self.scroll_x;
        if layout.rows.len() == 1 && !self.multiline {
            return Some(Bounds::new(point(x, element_bounds.origin.y), size(px(1.), element_bounds.size.height)));
        }
        let y = element_bounds.origin.y + self.insets.top + layout.line_height * row as f32 - self.scroll_y;
        Some(Bounds::new(point(x, y), size(px(1.), layout.line_height)))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(char_to_utf16(&self.text, self.index_at(point)))
    }
}

fn char_to_utf16(text: &str, char_index: usize) -> usize {
    text.chars().take(char_index).map(char::len_utf16).sum()
}

fn utf16_to_char(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    text.chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= utf16
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    /// A text area with `text`, 200 wide and 100 high, which has the focus.
    fn area<'a>(text: &str, wrap: LineWrap, cx: &'a mut TestAppContext) -> (Entity<TextField>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        struct Area(Entity<TextField>);
        impl Render for Area {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(200.)).h(px(100.)).child(self.0.clone())
            }
        }
        let (area, cx) = cx.add_window_view(|window, cx| {
            let field = crate::text_area::TextArea::form_field(cx);
            field.update(cx, |field, cx| {
                field.set_line_wrap(wrap, cx);
                field.set_text(text, cx);
                field.select_range(0, 0, cx);
            });
            TextField::focus(&field, window, cx);
            Area(field)
        });
        (area.read_with(&cx, |area, _| area.0.clone()), cx)
    }

    /// The first character of each row, the caret, and what is selected.
    fn state(field: &Entity<TextField>, cx: &VisualTestContext) -> (Vec<usize>, usize, (usize, usize)) {
        field.read_with(cx, |field, _| {
            let rows = field.layout.as_ref().map_or(Vec::new(), |layout| layout.rows.iter().map(|row| row.start).collect());
            (rows, field.caret, field.selection())
        })
    }

    #[gpui::test]
    fn the_caret_goes_by_rows(cx: &mut TestAppContext) {
        let text = format!("{}\nEnd", "words and ".repeat(9));
        let (field, mut cx) = area(&text, LineWrap::Words, cx);
        let cx = &mut cx;
        let (rows, ..) = state(&field, cx);
        assert!(rows.len() > 3 && rows[1..rows.len() - 1].iter().all(|start| text.as_bytes()[start - 1] == b' '), "{rows:?}");
        let mut after = |keys: &str| {
            cx.simulate_keystrokes(keys);
            state(&field, cx).1
        };
        assert_eq!(after("down"), rows[1]);
        assert_eq!(after("up"), 0);
        let (start, end) = if cfg!(target_os = "macos") { ("cmd-left", "cmd-right") } else { ("home", "end") };
        // The space it broke after belongs to the row, but a caret behind that is in the next one.
        assert_eq!(after(end), rows[1] - 1);
        assert_eq!(after(start), 0);
        assert_eq!(after("pagedown"), text.len());
        assert_eq!(after("pageup"), 0);
        cx.simulate_event(MouseDownEvent {
            position: point(px(2.), px(2.)),
            click_count: 3,
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(state(&field, cx).2, (0, rows[1] - 1), "a third press selects the row");
        cx.simulate_event(gpui::MouseUpEvent { position: point(px(2.), px(2.)), button: MouseButton::Left, ..Default::default() });
        // Right of the row's text.
        cx.simulate_click(point(px(199.), px(2.)), Modifiers::default());
        assert_eq!(state(&field, cx).1, rows[1] - 1);
    }

    /// As in the reference, from each end of a line and from its middle.
    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn alt_and_the_arrows_go_by_line_ends(cx: &mut TestAppContext) {
        let (field, mut cx) = area("one\ntwo\nthree", LineWrap::None, cx);
        let cx = &mut cx;
        let mut after = |caret: usize, keys: &str| {
            field.update(cx, |field, cx| field.select_range(caret, caret, cx));
            cx.simulate_keystrokes(keys);
            state(&field, cx).1
        };
        assert_eq!([after(5, "alt-up"), after(4, "alt-up"), after(0, "alt-up")], [4, 0, 0]);
        assert_eq!([after(5, "alt-down"), after(7, "alt-down"), after(13, "alt-down")], [7, 13, 13]);
    }

    /// A field of one line in a form's border, 200 wide, with the focus.
    fn line(text: &str, cx: &mut TestAppContext) -> (Entity<TextField>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        struct Form(Entity<TextField>);
        impl Render for Form {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().pt(px(50.)).child(crate::form::BorderedField::new(self.0.clone(), 200.))
            }
        }
        let (form, cx) = cx.add_window_view(|window, cx| {
            let field = cx.new(TextField::new);
            field.update(cx, |field, cx| field.show_text(text, cx));
            TextField::focus(&field, window, cx);
            Form(field)
        });
        (form.read_with(&cx, |form, _| form.0.clone()), cx)
    }

    fn mouse(at: (f32, f32), click_count: usize, cx: &mut VisualTestContext) {
        let position = point(px(at.0), px(at.1));
        cx.simulate_event(MouseDownEvent { position, click_count, button: MouseButton::Left, ..Default::default() });
    }

    fn release(at: (f32, f32), cx: &mut VisualTestContext) {
        let position = point(px(at.0), px(at.1));
        cx.simulate_event(gpui::MouseUpEvent { position, button: MouseButton::Left, ..Default::default() });
    }

    fn drag(at: (f32, f32), cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(at.0), px(at.1)), MouseButton::Left, Modifiers::default());
    }

    #[gpui::test]
    fn one_line_has_no_breaks(cx: &mut TestAppContext) {
        let (field, _) = line("one\ntwo", cx);
        assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "one two");
        let (field, _) = area("one\ntwo", LineWrap::None, cx);
        assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "one\ntwo");
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn the_middle_button_pastes_what_is_selected(cx: &mut TestAppContext) {
        let (field, mut cx) = line("one two", cx);
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        field.update(cx, |field, cx| field.select_range(4, 7, cx));
        cx.run_until_parked_with_frame();
        cx.update(|_, cx| assert_eq!(system_selection::read(cx).as_deref(), Some("two")));
        // Without a selection, the last one stays.
        field.update(cx, |field, cx| field.select_range(7, 7, cx));
        cx.run_until_parked_with_frame();
        let start = cx.update(|window, cx| field.read(cx).bounds_at(0, window, cx).expect("a caret").center());
        cx.simulate_mouse_down(start, MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_up(start, MouseButton::Middle, Modifiers::none());
        assert_eq!(field.read_with(cx, |field, _| (field.text().to_string(), field.caret)), ("twoone two".into(), 3));
        // Not let go on the field.
        cx.simulate_mouse_down(start, MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_up(point(px(5000.), px(5000.)), MouseButton::Middle, Modifiers::none());
        assert_eq!(field.read_with(cx, |field, _| field.text().to_string()), "twoone two");
        // A password isn't given away.
        field.update(cx, |field, cx| {
            field.is_password = true;
            field.select_range(0, 5, cx);
        });
        cx.run_until_parked_with_frame();
        cx.update(|_, cx| assert_eq!(system_selection::read(cx).as_deref(), Some("two")));
    }

    /// Starts to drag `text` from elsewhere, whose place there is told when it is moved.
    fn drag_text(text: &str, stays: bool, cx: &mut VisualTestContext) -> std::rc::Rc<std::cell::Cell<bool>> {
        let removed = std::rc::Rc::new(std::cell::Cell::new(false));
        let remove = removed.clone();
        cx.update(|_, cx| {
            let source = cx.new(|_| ()).downgrade();
            text_drag::TextDrag::start(text.into(), source.into(), 0..text.len(), stays, move |_, _| remove.set(true), cx);
        });
        removed
    }

    /// What fields in the reference do with text dragged over them, away from them and dropped.
    #[gpui::test]
    fn takes_dropped_text(cx: &mut TestAppContext) {
        let (field, mut cx) = line("hello world", cx);
        let cx = &mut cx;
        cx.update(|window, cx| window.blur(cx));
        field.update(cx, |field, cx| field.select_range(2, 5, cx));
        let shown = |cx: &VisualTestContext| {
            let (_, caret, selection) = state(&field, cx);
            (field.read_with(cx, |field, _| field.text().to_string()), caret, selection)
        };
        cx.run_until_parked_with_frame();
        let removed = drag_text("one\ntwo", false, cx);
        drag((60., 64.), cx);
        let at = state(&field, cx).1;
        assert!((3..11).contains(&at) && at != 5, "{at}");
        assert_eq!(shown(cx), ("hello world".into(), at, (at, at)));
        drag((60., 150.), cx);
        assert_eq!(shown(cx), ("hello world".into(), 5, (2, 5)), "it left");
        drag((60., 64.), cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), ("hello world".into(), 5, (2, 5)), "Escape");
        release((60., 64.), cx);
        assert!(!removed.get());

        let removed = drag_text("one\ntwo", false, cx);
        drag((60., 64.), cx);
        release((60., 64.), cx);
        cx.run_until_parked_with_frame();
        let text = format!("{}one two{}", &"hello world"[..at], &"hello world"[at..]);
        assert_eq!(shown(cx), (text, at + 7, (at, at + 7)));
        assert!(removed.get());
        cx.update(|window, cx| assert!(field.read(cx).is_focused(window)));

        // Over the border, and text that has to stay where it is.
        let removed = drag_text("X", true, cx);
        drag((3., 64.), cx);
        assert_eq!(state(&field, cx).1, 0);
        release((3., 64.), cx);
        assert!(shown(cx).0.starts_with("Xhello"));
        assert!(!removed.get());

        field.update(cx, |field, _| field.set_read_only(true));
        drag_text("Y", true, cx);
        drag((3., 64.), cx);
        release((3., 64.), cx);
        assert!(shown(cx).0.starts_with("Xhello"));
    }

    #[gpui::test]
    fn takes_text_from_other_programs(cx: &mut TestAppContext) {
        let (field, mut cx) = line("hello world", cx);
        let cx = &mut cx;
        field.update(cx, |field, cx| field.select_range(2, 5, cx));
        cx.run_until_parked_with_frame();
        let shown = |cx: &VisualTestContext| {
            let (_, caret, selection) = state(&field, cx);
            (field.read_with(cx, |field, _| field.text().to_string()), caret, selection)
        };
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        let entered = |to, cx: &mut VisualTestContext| {
            cx.simulate_event(gpui::FileDropEvent::TextEntered { position: at(to), text: gpui::ExternalText("one\r\ntwo".into()) });
            cx.run_until_parked_with_frame();
        };
        let over = (60., 64.);
        entered(over, cx);
        let place = state(&field, cx).1;
        assert_eq!(shown(cx), ("hello world".into(), place, (place, place)));
        assert_ne!(place, 5);
        cx.simulate_event(gpui::FileDropEvent::Exited);
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), ("hello world".into(), 5, (2, 5)), "it left the window");
        assert!(cx.update(|_, cx| text_drag::dragged(cx).is_none()));

        // Dropped on nothing.
        entered(over, cx);
        cx.simulate_event(gpui::FileDropEvent::Pending { position: at((60., 150.)) });
        cx.simulate_event(gpui::FileDropEvent::Submit { position: at((60., 150.)) });
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), ("hello world".into(), 5, (2, 5)));
        assert!(cx.update(|_, cx| text_drag::dragged(cx).is_none()));

        entered(over, cx);
        cx.simulate_event(gpui::FileDropEvent::Submit { position: at(over) });
        cx.run_until_parked_with_frame();
        let text = format!("{}one two{}", &"hello world"[..place], &"hello world"[place..]);
        assert_eq!(shown(cx), (text, place + 7, (place, place + 7)));
        assert!(cx.update(|_, cx| text_drag::dragged(cx).is_none()));
    }

    #[gpui::test]
    fn a_drag_goes_on_outside_of_the_field(cx: &mut TestAppContext) {
        let (field, mut cx) = line("one two three", cx);
        let cx = &mut cx;
        let selection = |cx: &VisualTestContext| state(&field, cx).2;
        mouse((40., 64.), 1, cx);
        let from = state(&field, cx).1;
        assert!(from > 0 && from < 13);
        drag((195., 64.), cx);
        assert_eq!(selection(cx), (from, 13));
        #[cfg(not(windows))]
        {
            drag((195., 10.), cx);
            assert_eq!(selection(cx), (0, from), "above it");
            drag((5., 150.), cx);
            assert_eq!(selection(cx), (from, 13), "below it");
        }
        release((5., 150.), cx);
        let last = selection(cx);
        drag((30., 64.), cx);
        assert_eq!(selection(cx), last, "nothing goes on after a release outside");
    }

    /// The pointer rests under the area, which scrolls on by itself (`Autoscroller`).
    #[gpui::test]
    fn a_drag_held_outside_of_an_area_goes_on(cx: &mut TestAppContext) {
        let (field, mut cx) = area(&"A line\n".repeat(200), LineWrap::Words, cx);
        let cx = &mut cx;
        let bottom = f32::from(field.read_with(cx, |field, _| field.area.bottom()));
        mouse((30., 10.), 1, cx);
        drag((30., bottom + 20.), cx);
        cx.run_until_parked_with_frame();
        let mut before = state(&field, cx).1;
        for _ in 0..3 {
            cx.advance_clock(crate::mouse_drag::AUTOSCROLL_DELAY);
            cx.run_until_parked_with_frame();
            let now = state(&field, cx).1;
            assert!(now > before, "{now} after {before}");
            before = now;
        }
        release((30., bottom + 20.), cx);
        cx.advance_clock(crate::mouse_drag::AUTOSCROLL_DELAY * 3);
        cx.run_until_parked_with_frame();
        assert_eq!(state(&field, cx).1, before);
    }

    #[gpui::test]
    fn a_drag_after_a_double_click_goes_on_from_the_word(cx: &mut TestAppContext) {
        let (field, mut cx) = line("one two three", cx);
        let cx = &mut cx;
        mouse((40., 64.), 2, cx);
        let (start, end) = state(&field, cx).2;
        assert_eq!((start, end), (4, 7));
        drag((195., 64.), cx);
        assert_eq!(state(&field, cx).2, (4, 13));
    }

    #[gpui::test]
    fn a_press_beside_the_text_places_the_caret(cx: &mut TestAppContext) {
        let (field, mut cx) = line("one two three", cx);
        let cx = &mut cx;
        mouse((198., 64.), 1, cx);
        release((198., 64.), cx);
        assert_eq!(state(&field, cx).1, 13);
        mouse((1., 64.), 1, cx);
        assert_eq!(state(&field, cx).1, 0);
        // A field that is turned off leaves the focus where it is.
        field.update_in(cx, |field, window, cx| {
            field.set_enabled(false, cx);
            window.blur(cx);
        });
        cx.run_until_parked();
        mouse((198., 64.), 1, cx);
        assert!(!field.update_in(cx, |field, window, _| field.is_focused(window)));
    }

    #[gpui::test]
    fn another_text_has_nothing_to_undo(cx: &mut TestAppContext) {
        let (field, mut cx) = line("", cx);
        let cx = &mut cx;
        let undo = if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" };
        cx.simulate_input("typed");
        field.update(cx, |field, cx| field.set_text("/a/path", cx));
        cx.simulate_keystrokes(undo);
        assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "/a/path");
        // An area takes that back too, as its document has it as a change.
        let (area, mut cx) = area("first", LineWrap::None, cx);
        let cx = &mut cx;
        area.update(cx, |area, cx| area.set_text("second", cx));
        cx.simulate_keystrokes(undo);
        cx.simulate_keystrokes(undo);
        assert_eq!(area.read_with(cx, |area, _| area.text().to_owned()), "first");
    }

    #[gpui::test]
    fn escape_clears_a_search_field(cx: &mut TestAppContext) {
        let (field, mut cx) = line("fix", cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("escape");
        assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "fix");
        field.update(cx, |field, _| field.clear_on_escape());
        cx.simulate_keystrokes("escape");
        assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "");
    }

    #[gpui::test]
    fn enter_starts_a_new_line_in_an_area(cx: &mut TestAppContext) {
        let (field, mut cx) = area("one two", LineWrap::None, cx);
        let cx = &mut cx;
        field.update(cx, |field, cx| field.select_range(3, 4, cx));
        cx.simulate_keystrokes("enter");
        field.read_with(cx, |field, _| assert_eq!((field.text(), field.caret()), ("one\ntwo", 4)));
        field.update(cx, |field, _| field.set_read_only(true));
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("enter");
        field.read_with(cx, |field, _| assert_eq!(field.text(), "one\ntwo"));
    }

    #[gpui::test]
    fn an_area_takes_tabs(cx: &mut TestAppContext) {
        let (field, mut cx) = area("ab", LineWrap::None, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("tab");
        field.read_with(cx, |field, _| assert_eq!((field.text(), field.caret()), ("\tab", 1)));
        field.update(cx, |field, cx| field.set_text("a\tb", cx));
        cx.run_until_parked_with_frame();
        field.read_with(cx, |field, _| {
            let row = &field.layout.as_ref().expect("a layout").rows[0];
            let (after, tab) = (row.x(2), row.x(1));
            assert!(after > tab + px(40.), "{after:?} {tab:?}");
            // On the nearer side of the tab.
            assert_eq!([row.closest(tab + px(2.)), row.closest(after - px(2.)), row.closest(after + px(100.))], [1, 2, 3]);
        });
        field.update(cx, |field, _| field.set_read_only(true));
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("tab");
        field.read_with(cx, |field, _| assert_eq!(field.text(), "a\tb"));
    }

    /// A text after an action. In both the caret is a `|`, and the other end of what is selected a bracket.
    fn after_action(field: &Entity<TextField>, text: &str, id: &str, cx: &mut VisualTestContext) -> String {
        field.update_in(cx, |field, window, cx| {
            let plain = text.replace(['[', ']'], "");
            let caret = plain.find('|').expect("a caret");
            let other = text.replace('|', "").find(['[', ']']);
            field.multiline = true;
            field.set_text(&plain.replace('|', ""), cx);
            field.select_range(other.unwrap_or(caret), caret, cx);
            field.perform(&PerformAction { id: id.to_owned().into() }, window, cx);
            let (caret, anchor) = (field.caret, field.anchor.unwrap_or(field.caret));
            let mut text: Vec<char> = field.text.chars().collect();
            text.insert(caret, '|');
            if anchor != caret {
                text.insert(if anchor > caret { anchor + 1 } else { anchor }, if anchor > caret { ']' } else { '[' });
            }
            text.into_iter().collect()
        })
    }

    /// The digits of a color field, 48 pixels wide inside its margins of 9 and 6: how far IntelliJ scrolls them.
    /// What the editor's actions give in a field, as recorded in IntelliJ: `|` is the caret and `[` or `]` the selection's other end.
    #[gpui::test]
    fn word_actions_work_as_in_the_editor(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (field, mut cx) = cx.add_window_view(|_, cx| TextField::new(cx));
        let cx = &mut cx;
        cx.update(|_, cx| crate::clipboard::keep_private(Some(String::new()), cx));
        let act = |camel: bool, text: &str, id: &str, cx: &mut VisualTestContext| {
            let settings = match camel {
                true => |_: &App| WordSettings { camel: true, ..Default::default() },
                false => |_: &App| WordSettings::default(),
            };
            cx.update(|_, cx| cx.set_global(crate::words::WordSettingsSource(settings)));
            after_action(&field, text, id, cx)
        };
        for (camel, before, id, after) in [
            (false, "|fooBar baz", "EditorNextWord", "fooBar| baz"),
            (true, "|fooBar baz", "EditorNextWord", "foo|Bar baz"),
            (false, "|fooBar baz", "EditorNextWordInDifferentHumpsMode", "foo|Bar baz"),
            (true, "|fooBar baz", "EditorNextWordInDifferentHumpsMode", "fooBar| baz"),
            (false, "fooBar|", "EditorPreviousWordInDifferentHumpsModeWithSelection", "foo|Bar]"),
            // Nothing to go to, so the selection stays.
            (false, "foo[Bar|", "EditorNextWord", "foo[Bar|"),
            // The start of the next line, and the end of the one before.
            (false, "one|\n\n  two", "EditorNextWord", "one\n|\n  two"),
            (false, "one\n|  two", "EditorPreviousWord", "one|\n  two"),
            (false, "fooBar| baz", "EditorDeleteToWordStart", "| baz"),
            (false, "fooBar| baz", "EditorDeleteToWordStartInDifferentHumpsMode", "foo| baz"),
            (true, "|fooBar baz", "EditorDeleteToWordEnd", "|Bar baz"),
            // The word, the line and the text.
            (false, "one t|wo\nend", "EditorSelectWord", "one [two|\nend"),
            (false, "one [two|\nend", "EditorSelectWord", "[one two|\nend"),
            (false, "[one two|\nend", "EditorSelectWord", "[one two\nend|"),
            (true, "snake_|caseName", "EditorSelectWord", "snake_|case]Name"),
            (true, "snake|_caseName", "EditorSelectWord", "[snake_case|Name"),
            (false, "f|ooBar baz", "EditorToggleCase", "[foobar| baz"),
            (false, "[foo|bar baz", "EditorToggleCase", "[FOO|bar baz"),
        ] {
            assert_eq!(act(camel, before, id, cx), after, "{id} in {before:?}, camel {camel}");
        }
        // Emacs' cuts, which line breaks don't stop.
        for (before, id, after, cut) in [
            ("one|\n  two three", "EditorKillToWordEnd", "one| three", "\n  two"),
            ("one\n  |two", "EditorKillToWordStart", "|two", "one\n  "),
            ("a [bc| d", "EditorKillRingSave", "a [bc| d", "bc"),
            ("a [bc| d", "EditorKillRegion", "a | d", "bc"),
            ("a |bc] d", "EditorKillRingSave", "a |bc] d", "bc"),
            ("a |bc] d", "EditorKillRegion", "a | d", "bc"),
            // Nothing is selected or nothing follows: what was cut before stays.
            ("a b|c d", "EditorKillRingSave", "a b|c d", "bc"),
            ("a b|c d", "EditorKillRegion", "a b|c d", "bc"),
            ("end|", "EditorKillToWordEnd", "end|", "bc"),
            ("|end", "EditorKillToWordStart", "|end", "bc"),
            ("fooBar| baz", "EditorKillToWordStart", "| baz", "fooBar"),
            ("|fooBar baz", "EditorKillToWordEnd", "| baz", "fooBar"),
            ("one tw|o three", "EditorKillToWordStart", "one |o three", "tw"),
            // From the caret, whatever is selected.
            ("one [two| three", "EditorKillToWordEnd", "one [two|", " three"),
            ("one [two| three", "EditorKillToWordStart", "one | three", "two"),
            ("one|\n", "EditorKillToWordEnd", "one|", "\n"),
            ("one\n\n|two", "EditorKillToWordStart", "|two", "one\n\n"),
        ] {
            assert_eq!(act(false, before, id, cx), after, "{id} in {before:?}");
            assert_eq!(cx.update(|_, cx| crate::clipboard::read(cx)).as_deref(), Some(cut), "{id} in {before:?}");
        }
        cx.update(|_, cx| crate::clipboard::keep_private(None, cx));
    }

    /// Of the 12 000 cases compared with the reference, each action at each caret and selection of a text, some of each kind: the
    /// text before and after, and what is cut.
    #[gpui::test]
    fn line_actions_work_as_in_the_reference(cx: &mut TestAppContext) {
        let (field, mut cx) = area("", LineWrap::None, cx);
        let cx = &mut cx;
        cx.update(|_, cx| crate::clipboard::keep_private(Some(String::new()), cx));
        let act = |before: &str, id: &'static str, cx: &mut VisualTestContext| {
            cx.update(|_, cx| crate::clipboard::write("before".into(), cx));
            let after = after_action(&field, before, id, cx);
            (after, cx.update(|_, cx| crate::clipboard::read(cx)).filter(|text| text != "before"))
        };
        for (id, before, after, cut) in [
            ("$SelectAll", "|ab cD\n  ef \n\ng h", "|ab cD\n  ef \n\ng h]", None),
            ("$SelectAll", "ab |cD\n  ef \n\ng h", "[ab cD\n  ef \n\ng h|", None),
            ("$SelectAll", "|ab c]D\n  ef \n\ng h", "|ab cD\n  ef \n\ng h]", None),
            ("EditorSelectLine", "ab |cD\n  ef \n\ng h", "[ab cD\n|  ef \n\ng h", None),
            ("EditorSelectLine", "ab [cD\n  |ef \n\ng h", "[ab cD\n  ef \n|\ng h", None),
            ("EditorSelectLine", "ab |cD\n  ]ef \n\ng h", "[ab cD\n  ef \n|\ng h", None),
            ("EditorSelectLine", "ab cD\n  ef \n\n|g h", "ab cD\n  ef \n\n[g h|", None),
            ("EditorSelectSingleLineAtCaret", "|ab cD\n  ef \n\ng h", "|ab cD\n]  ef \n\ng h", None),
            ("EditorSelectSingleLineAtCaret", "ab |cD\n  ef \n\ng h", "[ab cD\n|  ef \n\ng h", None),
            ("EditorSelectSingleLineAtCaret", "ab [cD\n  |ef \n\ng h", "ab cD\n[  ef \n|\ng h", None),
            ("EditorSelectSingleLineAtCaret", "ab cD\n  ef \n\ng| h", "ab cD\n  ef \n\n|g h]", None),
            ("EditorLineStart", "ab cD\n  ef| \n\ng h", "ab cD\n  |ef \n\ng h", None),
            ("EditorLineStart", "ab cD\n  |ef \n\ng h", "ab cD\n|  ef \n\ng h", None),
            ("EditorLineStart", "ab cD\n|  ef \n\ng h", "ab cD\n  |ef \n\ng h", None),
            ("EditorLineStart", "ab [cD\n | ef \n\ng h", "ab cD\n|  ef \n\ng h", None),
            ("EditorLineStart", "ab cD\n  ef \n|\ng h", "ab cD\n  ef \n\ng| h", None),
            ("EditorLineStartWithSelection", "ab cD\n  ef| \n\ng h", "ab cD\n  |ef] \n\ng h", None),
            ("EditorLineStartWithSelection", "ab [cD\n|  ef \n\ng h", "ab [cD\n  |ef \n\ng h", None),
            ("EditorHungryBackSpace", "ab cD\n  ef \n|\ng h", "ab cD\n  ef|\ng h", None),
            ("EditorHungryBackSpace", "ab cD\n  e|f \n\ng h", "ab cD\n  |f \n\ng h", None),
            ("EditorHungryBackSpace", "ab [cD\n  |ef \n\ng h", "ab |ef \n\ng h", None),
            ("EditorHungryBackSpace", "|ab c]D\n  ef \n\ng h", "|ab c]D\n  ef \n\ng h", None),
            ("EditorDeleteLine", "ab |cD\n  ef \n\ng h", "  e|f \n\ng h", None),
            ("EditorDeleteLine", "ab cD\n  |ef \n\ng h", "ab cD\n\ng| h", None),
            ("EditorDeleteLine", "ab cD\n  ef \n\ng |h", "ab cD\n  ef \n|", None),
            ("EditorDeleteLine", "ab [cD\n  |ef \n\ng h", "\ng| h", None),
            ("EditorDeleteLine", "ab |cD\n  ]ef \n\ng h", "\ng |h", None),
            ("EditorDeleteLine", "ab[ cD\n|  ef \n\ng h", "|  ef \n\ng h", None),
            ("EditorDeleteLine", "[ab cD\n  e|f \n\ng h", "\ng |h", None),
            ("EditorDeleteToLineEnd", "ab |cD\n  ef \n\ng h", "ab |\n  ef \n\ng h", None),
            ("EditorDeleteToLineEnd", "ab cD|\n  ef \n\ng h", "ab cD|  ef \n\ng h", None),
            ("EditorDeleteToLineEnd", "ab cD\n  ef| \n\ng h", "ab cD\n  ef|\ng h", None),
            ("EditorDeleteToLineEnd", "ab [cD\n  |ef \n\ng h", "ab |ef \n\ng h", None),
            ("EditorDeleteToLineEnd", "ab cD\n  ef \n\ng h|", "ab cD\n  ef \n\ng h|", None),
            ("EditorDeleteToLineStart", "ab |cD\n  ef \n\ng h", "|cD\n  ef \n\ng h", None),
            ("EditorDeleteToLineStart", "ab cD\n|  ef \n\ng h", "ab cD|  ef \n\ng h", None),
            ("EditorDeleteToLineStart", "ab |cD\n  ]ef \n\ng h", "ab |ef \n\ng h", None),
            ("EditorDeleteToLineStart", "|ab cD\n  ef \n\ng h", "|ab cD\n  ef \n\ng h", None),
            ("EditorCutLineEnd", "ab |cD\n  ef \n\ng h", "ab |\n  ef \n\ng h", Some("cD")),
            ("EditorCutLineEnd", "ab cD|\n  ef \n\ng h", "ab cD|  ef \n\ng h", Some("\n")),
            ("EditorCutLineEnd", "ab cD\n  ef| \n\ng h", "ab cD\n  ef|\ng h", Some(" \n")),
            ("EditorCutLineEnd", "ab [cD\n  |ef \n\ng h", "ab [cD\n  |\n\ng h", Some("ef ")),
            ("EditorCutLineEnd", "ab |cD\n  ]ef \n\ng h", "ab |\n  ]ef \n\ng h", Some("cD")),
            ("EditorCutLineBackward", "ab |cD\n  ef \n\ng h", "|cD\n  ef \n\ng h", Some("ab ")),
            ("EditorCutLineBackward", "ab cD\n  |ef \n\ng h", "|ef \n\ng h", Some("ab cD\n  ")),
            ("EditorCutLineBackward", "ab [cD\n  |ef \n\ng h", "|ef \n\ng h", Some("ab cD\n  ")),
            ("EditorCutLineBackward", "ab cD\n | e]f \n\ng h", "| e]f \n\ng h", Some("ab cD\n ")),
            ("EditorJoinLines", "ab |cD\n  ef \n\ng h", "ab cD |ef \n\ng h", None),
            ("EditorJoinLines", "ab cD\n  |ef \n\ng h", "ab cD\n  ef  |\ng h", None),
            ("EditorJoinLines", "ab cD\n  ef \n\ng| h", "ab cD\n  ef \n\ng| h", None),
            ("EditorJoinLines", "ab [cD\n  |ef \n\ng h", "ab [cD |ef \n\ng h", None),
            ("EditorJoinLines", "ab |cD\n  ]ef \n\ng h", "ab [cD |ef \n\ng h", None),
            ("EditorJoinLines", "ab[ cD\n|  ef \n\ng h", "ab[ cD\n|  ef \n\ng h", None),
            ("EditorJoinLines", "ab [cD\n  ef \n\ng| h", "ab [cD ef   g| h", None),
            ("EditorJoinLines", "ab| c]D\n  ef \n\ng h", "ab[ c|D\n  ef \n\ng h", None),
        ] {
            assert_eq!(act(before, id, cx), (after.into(), cut.map(str::to_owned)), "{id} in {before:?}");
        }
        // Nothing is changed or cut in a text that is only for reading.
        field.update(cx, |field, _| field.set_read_only(true));
        for id in ["$Cut", "EditorCutLineEnd", "EditorCutLineBackward", "EditorKillToWordEnd", "EditorKillToWordStart", "EditorKillRegion"]
        {
            let kept = (id == "EditorKillRegion").then(|| "b c".to_owned());
            assert_eq!(act("a[b c|d", id, cx), ("a[b c|d".into(), kept), "{id}");
        }
        for id in ["EditorDeleteLine", "EditorJoinLines", "EditorToggleCase", "EditorDeleteToLineEnd"] {
            assert_eq!(act("a|b\ncd", id, cx), ("a|b\ncd".into(), None), "{id}");
        }
        cx.update(|_, cx| crate::clipboard::keep_private(None, cx));
    }

    /// The answers are the reference's: where a key puts the ends of a selection that starts at 2.
    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn keys_move_and_delete_as_in_the_reference(cx: &mut TestAppContext) {
        const TEXT: &str = "ab cD\n  ef \n\ng h";
        let (field, mut cx) = area("", LineWrap::None, cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&field.read(cx).focus_handle.clone(), cx);
        });
        let press = |key: &str, (mark, dot): (usize, usize), cx: &mut VisualTestContext| {
            field.update(cx, |field, cx| {
                field.set_text(TEXT, cx);
                field.select_range(mark, dot, cx);
            });
            cx.run_until_parked_with_frame();
            cx.simulate_keystrokes(key);
            field.read_with(cx, |field, _| (field.text().to_string(), field.anchor.unwrap_or(field.caret), field.caret))
        };
        let moves: &[(&str, &[(usize, usize, usize)])] = &[
            ("right", &[(0, 2, 2), (2, 3, 3), (4, 5, 5)]),
            ("left", &[(0, 0, 0), (2, 1, 1), (4, 2, 2)]),
            ("shift-right", &[(0, 2, 1), (4, 2, 5)]),
            ("shift-left", &[(0, 2, 0), (4, 2, 3)]),
            ("alt-right", &[(3, 5, 5), (5, 8, 8), (8, 11, 11), (11, 13, 13), (12, 13, 13), (16, 2, 16)]),
            ("alt-left", &[(0, 2, 0), (3, 0, 0), (6, 5, 5), (8, 5, 5), (12, 11, 11), (14, 13, 13)]),
            ("alt-shift-right", &[(3, 2, 5), (5, 2, 8)]),
            ("alt-shift-left", &[(6, 2, 5), (14, 2, 13)]),
            ("alt-shift-down", &[(4, 2, 6), (8, 2, 12), (13, 2, 16)]),
            ("alt-shift-up", &[(4, 2, 0), (8, 2, 6), (13, 2, 13)]),
            ("ctrl-n", &[(1, 7, 7), (8, 12, 12), (13, 13, 13)]),
            ("ctrl-p", &[(8, 2, 2), (13, 12, 12)]),
            ("shift-enter", &[(4, 2, 4)]),
        ];
        for (key, cases) in moves {
            for &(caret, start, end) in *cases {
                assert_eq!(press(key, (2, caret), cx), (TEXT.to_string(), start, end), "{key} at {caret}");
            }
        }
        // A word goes as far as its paragraph, and what is selected stays in what is left.
        let deletions = [
            ("alt-delete", (0, 0), "cD\n  ef \n\ng h", (0, 0)),
            ("alt-delete", (3, 3), "ab \n  ef \n\ng h", (3, 3)),
            ("alt-delete", (5, 5), "ab cD  ef \n\ng h", (5, 5)),
            ("alt-delete", (0, 4), "cD\n  ef \n\ng h", (0, 1)),
            ("alt-delete", (16, 16), "ab cD\n  ef \n\ng h", (16, 16)),
            ("alt-backspace", (5, 5), "ab \n  ef \n\ng h", (3, 3)),
            ("alt-backspace", (6, 6), "ab cD  ef \n\ng h", (5, 5)),
            ("alt-backspace", (8, 8), "ab cD\nef \n\ng h", (6, 6)),
            ("alt-backspace", (3, 8), "cD\n  ef \n\ng h", (0, 5)),
            ("alt-backspace", (0, 0), "ab cD\n  ef \n\ng h", (0, 0)),
        ];
        for (key, selected, after, (start, end)) in deletions {
            assert_eq!(press(key, selected, cx), (after.to_string(), start, end), "{key} at {selected:?}");
        }
    }

    #[gpui::test]
    fn a_password_stays_in_its_field(cx: &mut TestAppContext) {
        let (field, mut cx) = area("", LineWrap::None, cx);
        let cx = &mut cx;
        field.update(cx, |field, cx| {
            (field.multiline, field.takes_tabs, field.is_password, field.echo) = (false, false, true, Some(ECHO));
            field.set_text("one twö three", cx);
            field.select_range(6, 6, cx);
        });
        cx.update(|window, cx| {
            crate::clipboard::write("before".into(), cx);
            assert!(!describe_focused(window, cx).expect("a focused field").contains("one"));
        });
        let perform = |id: &'static str, cx: &mut VisualTestContext| {
            cx.dispatch_action(PerformAction { id: id.into() });
            state(&field, cx)
        };
        assert_eq!(perform("EditorPreviousWordWithSelection", cx).2, (0, 6));
        assert_eq!(perform("EditorNextWord", cx).1, 13);
        assert_eq!(perform("$SelectAll", cx).2, (0, 13));
        for id in ["$Copy", "$Cut", "EditorCutLineBackward"] {
            perform(id, cx);
        }
        for keys in if cfg!(target_os = "macos") { ["cmd-c", "cmd-x"] } else { ["ctrl-c", "ctrl-x"] } {
            cx.simulate_keystrokes(keys);
        }
        cx.update(|_, cx| assert_eq!(crate::clipboard::read(cx).as_deref(), Some("before")));
        // The dots are as wide as each other, and longer than most letters in bytes.
        let at = |character: usize, cx: &mut VisualTestContext| {
            cx.update(|window, cx| field.read(cx).bounds_at(character, window, cx).expect("a caret").center())
        };
        let (middle, next) = (at(7, cx), at(8, cx));
        assert!((next.x - middle.x).as_f32().fract() == 0. && next.x > middle.x + px(2.));
        cx.simulate_click(middle, Modifiers::default());
        assert_eq!(state(&field, cx).1, 7);
        cx.simulate_click(next - point(px(1.), px(0.)), Modifiers::default());
        assert_eq!(state(&field, cx).1, 7, "in front of the one it is on, also at its end");
        cx.simulate_keystrokes("backspace");
        field.update(cx, |field, cx| {
            assert_eq!(field.text(), "one tw three");
            field.undo(cx);
            assert_eq!(field.text(), "one tw three", "nothing keeps what was removed");
        });
        cx.simulate_event(MouseDownEvent { position: middle, click_count: 2, button: MouseButton::Left, ..Default::default() });
        assert_eq!(state(&field, cx).2, (0, 12));
    }

    #[test]
    fn scrolls_as_a_swing_text_field() {
        let digit = 7.18;
        let scrolled = |from: f32, caret: usize, digits: usize| {
            let at = |characters: usize| px(characters as f32 * digit);
            f32::from(scroll_to_caret(px(from), at(caret), at(digits), px(48.), px(9.)))
        };
        // At the end of the text.
        assert_eq!([6, 7, 8, 10, 12].map(|digits| scrolled(0., digits, digits)), [0., 3., 10., 25., 39.]);
        // Going right from its start.
        let mut scroll = 0.;
        let going_right = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map(|caret| {
            scroll = scrolled(scroll, caret, 12);
            scroll
        });
        assert_eq!(going_right, [0., 0., 0., 0., 0., 7., 14., 21., 28., 35., 39., 39.]);
        // Going left the caret itself is brought into view.
        assert_eq!([scrolled(39., 6, 12), scrolled(39., 5, 12), scrolled(35., 0, 12)], [39., 35., 0.]);
        // Less text than before.
        assert_eq!(scrolled(39., 6, 6), 0.);
    }

    /// Whether a field scrolls as its width changes: it keeps the text's place, but leaves no gap after its end.
    #[gpui::test]
    fn only_a_moved_caret_scrolls_a_field(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        struct Field(Entity<TextField>, f32);
        impl Render for Field {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(self.1)).h(px(30.)).child(self.0.clone())
            }
        }
        let (view, mut cx) = cx.add_window_view(|_, cx| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text("some text that is much longer than the field it is in, however wide", cx);
                field
            });
            Field(field, 200.)
        });
        let cx = &mut cx;
        let field = view.read_with(cx, |view, _| view.0.clone());
        let mut at = |width: f32, change: &dyn Fn(&mut TextField, &mut Context<TextField>)| {
            field.update(cx, |field, cx| change(field, cx));
            view.update(cx, |view, cx| {
                view.1 = width;
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            field.read_with(cx, |field, _| {
                let widest = field.layout.as_ref().expect("a text").rows[0].width;
                (f32::from(field.scroll_x), f32::from(kept_scroll(px(9999.), widest, field.area.size.width)))
            })
        };
        let opened = at(200., &|_, _| {});
        assert!(opened.0 > 0. && opened.0 == opened.1, "a new field shows its caret, at the end: {opened:?}");
        let wider = at(300., &|_, _| {});
        assert!(wider.0 < opened.0 && wider.0 == wider.1, "no gap after the text: {wider:?}");
        assert_eq!(at(200., &|_, _| {}).0, wider.0, "narrower, it stays where it is");
        assert_eq!(at(200., &|field, cx| field.select_range(0, 0, cx)).0, 0.);
        assert_eq!(at(120., &|_, _| {}).0, 0.);
        let end = at(120., &|field, cx| field.move_to_end(cx));
        assert!(end.0 > 0. && end.0 == end.1, "{end:?}");
        // A text that is set scrolls to its end, though the caret is where it was.
        at(300., &|_, _| {});
        let set = at(120., &|field, cx| {
            let text = field.text().to_string();
            field.set_text(&text, cx);
        });
        assert_eq!(set.0, set.1);
    }
}
