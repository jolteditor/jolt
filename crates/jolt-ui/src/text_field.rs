//! A single-line text field: text with a caret and a selection, typed through gpui's input handler
//! and edited by the same IntelliJ action ids as the editor (its "Editor" key context), so the
//! keymap's shortcuts work in it. Actions it does not handle (Enter, Escape, ...) go on to its
//! owner, which also hears [`TextFieldEvent`]s.

use std::ops::Range;

use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Styled,
    TextAlign, TextRun, UTF16Selection, Window, canvas, div, fill, point, px, size,
};

use crate::{ActiveTheme, FontMetrics, PerformAction};

pub enum TextFieldEvent {
    Changed,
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
    /// The text's bounds and shaped line at the last paint, for hit testing.
    layout: Option<(Bounds<Pixels>, ShapedLine)>,
    dragging: bool,
    undo: Vec<(String, usize)>,
    /// The text ends at the right edge (`JTextField.RIGHT`), as a spinner's does.
    align_right: bool,
    /// The placeholder is a `JBTextField`'s empty text, see [`Self::set_empty_text`].
    empty_text: bool,
    /// The text's baseline below the top, when the owner places it.
    baseline: Option<i32>,
    /// A disabled field shows its text in the inactive color (`TextField.inactiveForeground`).
    enabled: bool,
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            anchor: None,
            marked: None,
            placeholder: SharedString::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_x: px(0.),
            style: None,
            enabled: true,
            layout: None,
            dragging: false,
            undo: Vec::new(),
            align_right: false,
            empty_text: false,
            baseline: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the whole text and selects it, as a field filled in by code is.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.to_owned();
        self.anchor = Some(0);
        self.caret = self.len();
        self.marked = None;
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    /// Selects the characters from `start` to `end`, the caret at `end`.
    pub fn select_range(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        self.anchor = Some(start.min(self.len()));
        self.caret = end.min(self.len());
        cx.notify();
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

    pub fn set_align_right(&mut self, align_right: bool) {
        self.align_right = align_right;
    }

    /// Enables or disables the field: a disabled one shows its text in the inactive color.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    pub fn set_style(&mut self, style: TextFieldStyle) {
        self.style = Some(style);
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

    fn selection(&self) -> (usize, usize) {
        let anchor = self.anchor.unwrap_or(self.caret);
        (anchor.min(self.caret), anchor.max(self.caret))
    }

    fn replace(&mut self, start: usize, end: usize, text: &str, cx: &mut Context<Self>) {
        // Line breaks are not part of a single-line field.
        let text = text.replace(['\n', '\r'], " ");
        self.undo.push((self.text.clone(), self.caret));
        let (start_byte, end_byte) = (self.byte(start), self.byte(end));
        self.text.replace_range(start_byte..end_byte, &text);
        self.caret = start + text.chars().count();
        self.anchor = None;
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
        cx.notify();
    }

    fn word_boundary(&self, from: usize, forward: bool) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = from;
        if forward {
            while i < chars.len() && !word(chars[i]) {
                i += 1;
            }
            while i < chars.len() && word(chars[i]) {
                i += 1;
            }
        } else {
            while i > 0 && !word(chars[i - 1]) {
                i -= 1;
            }
            while i > 0 && word(chars[i - 1]) {
                i -= 1;
            }
        }
        i
    }

    fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        let id = action.id.as_ref();
        let (base, extend) = match id.strip_suffix("WithSelection") {
            Some(base) => (base, true),
            None => (id, false),
        };
        let (start, end) = self.selection();
        let has_selection = start != end;
        match base {
            "EditorLeft" if has_selection && !extend => self.move_to(start, false, cx),
            "EditorRight" if has_selection && !extend => self.move_to(end, false, cx),
            "EditorLeft" => self.move_to(self.caret.saturating_sub(1), extend, cx),
            "EditorRight" => self.move_to(self.caret + 1, extend, cx),
            "EditorLineStart" | "EditorTextStart" => self.move_to(0, extend, cx),
            "EditorLineEnd" | "EditorTextEnd" => self.move_to(self.len(), extend, cx),
            "EditorPreviousWord" => self.move_to(self.word_boundary(self.caret, false), extend, cx),
            "EditorNextWord" => self.move_to(self.word_boundary(self.caret, true), extend, cx),
            "$SelectAll" => self.select_all(cx),
            "$Copy" | "$Cut" if has_selection => {
                let text: String = self.text.chars().skip(start).take(end - start).collect();
                crate::clipboard::write(text, cx);
                if base == "$Cut" {
                    self.replace(start, end, "", cx);
                }
            }
            "$Paste" => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.replace(start, end, &text, cx);
                }
            }
            "$Undo" => {
                if let Some((text, caret)) = self.undo.pop() {
                    self.text = text;
                    self.caret = caret.min(self.len());
                    self.anchor = None;
                    cx.emit(TextFieldEvent::Changed);
                    cx.notify();
                }
            }
            "EditorBackSpace" if has_selection => self.replace(start, end, "", cx),
            "EditorBackSpace" if self.caret > 0 => self.replace(self.caret - 1, self.caret, "", cx),
            "EditorDelete" if has_selection => self.replace(start, end, "", cx),
            "EditorDelete" if self.caret < self.len() => self.replace(self.caret, self.caret + 1, "", cx),
            "EditorDeleteToWordStart" => {
                let from = if has_selection { start } else { self.word_boundary(self.caret, false) };
                self.replace(from, end.max(self.caret), "", cx);
            }
            "EditorBackSpace" | "EditorDelete" => {}
            _ => cx.propagate(),
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let Some((bounds, shaped)) = &self.layout else { return self.caret };
        let byte = shaped.closest_index_for_x(position.x - bounds.origin.x + self.scroll_x);
        self.text[..byte.min(self.text.len())].chars().count()
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let index = self.index_at(event.position);
        if event.click_count >= 2 {
            self.anchor = Some(0);
            self.caret = self.len();
        } else {
            self.move_to(index, event.modifiers.shift, cx);
            self.dragging = true;
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging && event.pressed_button == Some(MouseButton::Left) {
            let index = self.index_at(event.position);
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
            style.color = theme.color_or("TextField.inactiveForeground", 0x6F737A);
        }
        use gpui::prelude::FluentBuilder as _;
        let enabled = self.enabled;
        let focused = enabled && self.focus_handle.is_focused(window);
        let entity = cx.entity();
        let text = self.text.clone();
        let placeholder = self.placeholder.clone();
        let (start, end) = self.selection();
        let (start_byte, end_byte, caret_byte) = (self.byte(start), self.byte(end), self.byte(self.caret));
        let scroll_x = self.scroll_x;
        let align_right = self.align_right;
        let empty_text = self.empty_text;
        let fixed_baseline = self.baseline;
        // `StatusText.DEFAULT_ATTRIBUTES`: grayed (`NamedColorUtil.getInactiveTextColor`).
        let empty_text_color = theme.color_or("Component.infoForeground", 0x73767C);
        let focus_handle = self.focus_handle.clone();
        div()
            .id("text-field")
            .size_full()
            .overflow_hidden()
            .when(enabled, |field| {
                field
                    .key_context("Editor")
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::perform))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        if enabled {
                            window.handle_input(&focus_handle, ElementInputHandler::new(bounds, entity.clone()), cx);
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
                        let run = TextRun {
                            len: shown.len(),
                            font: style.font.clone(),
                            color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(shown.into(), style.font_size, &[run], None);
                        let height = f32::from(bounds.size.height) as i32;
                        let baseline = match fixed_baseline {
                            Some(baseline) => baseline,
                            None if style.top_aligned => metrics.ascent,
                            None => metrics.string_y(height),
                        };
                        let top = bounds.origin.y + metrics.top_for_baseline(baseline);
                        // Right-aligned text ends a caret's width before the edge.
                        let align = if align_right { (bounds.size.width - shaped.width - px(1.)).max(px(0.)) } else { px(0.) };
                        let x = bounds.origin.x + align - scroll_x;
                        if focused && start_byte != end_byte && !text.is_empty() {
                            // `FieldView.modelToView`: the line's rectangle, as tall as the font
                            // (`FontMetrics.getHeight`, with its leading).
                            let (x0, x1) = (shaped.x_for_index(start_byte), shaped.x_for_index(end_byte));
                            window.paint_quad(fill(
                                Bounds::new(point(x + x0, top), size(x1 - x0, px(metrics.height as f32))),
                                style.selection,
                            ));
                        }
                        if empty_text && text.is_empty() && !style.top_aligned {
                            // Darcula's margin (2) less the colored component's ipad (1) on each
                            // side, and the colored component's 1 pixel text border.
                            let baseline = 1 + metrics.colored_component_baseline(height - 2);
                            let origin = point(x + px(1.), bounds.origin.y + metrics.top_for_baseline(baseline));
                            shaped.paint(origin, metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                        } else if show_placeholder && style.top_aligned {
                            // A text area's empty text (`StatusText`) is a colored component's,
                            // its text border a pixel below the first line's top.
                            shaped.paint(point(x, top + px(1.)), metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                        } else {
                            shaped.paint(point(x, top), metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                        }
                        if focused {
                            // `DefaultCaret.paint`: the line's rectangle from `modelToView`, as tall
                            // as the font (`FontMetrics.getHeight`), a pixel wide.
                            let caret_x = if text.is_empty() { px(0.) } else { shaped.x_for_index(caret_byte) };
                            window.paint_quad(fill(
                                Bounds::new(point(x + caret_x, top), size(px(1.), px(metrics.height as f32))),
                                style.caret,
                            ));
                        }
                        let text_bounds = Bounds::new(point(bounds.origin.x + align, bounds.origin.y), bounds.size);
                        let layout = if text.is_empty() { None } else { Some((text_bounds, shaped)) };
                        entity.update(cx, |this, _| this.layout = layout);
                    },
                )
                .size_full(),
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
        Some(self.text.chars().skip(start).take(end - start).collect())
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
        let (_, shaped) = self.layout.as_ref()?;
        let byte = self.byte(utf16_to_char(&self.text, range.start));
        let x = element_bounds.origin.x + shaped.x_for_index(byte) - self.scroll_x;
        Some(Bounds::new(point(x, element_bounds.origin.y), size(px(1.), element_bounds.size.height)))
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
