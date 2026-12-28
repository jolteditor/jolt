// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ImplementationViewComponent.java (tuneEditor)
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewEditorsPanel.kt (createEditor)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorSizeManager.java (getPreferredSize)
// - platform/platform-impl/src/com/intellij/ui/EditorTextField.java
// - platform/platform-impl/src/com/intellij/ui/EditorTextFieldCellRenderer.java

//! An editor that shows a few lines of a file by themselves, wrapped to its width, with the numbers they
//! have in the file; or by themselves without numbers, not wrapped.

use super::*;
use crate::markup::RangeHighlighter;

/// `additionalColumnsCount` of `IntentionPreviewEditorsPanel.createEditor`.
const COLUMNS_AFTER_TEXT: f32 = 4.;
/// `additionalColumnsCount` of an `EditorTextField` of several lines.
const FIELD_COLUMNS_AFTER_TEXT: f32 = 1.;

/// Which lines of a file they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Excerpt {
    /// The first one, from 0; without it, no numbers show.
    pub first_line: Option<usize>,
    /// The largest number to have room for (`getMaxLineNumber`).
    pub largest_number: usize,
}

impl Excerpt {
    pub(super) fn gutter(&self, cx: &App) -> GutterLayout {
        let gaps = crate::gutter::GutterGaps::of(cx.theme());
        match self.first_line {
            Some(_) => GutterLayout::with_icons_area(
                line_number_width(self.largest_number, cx.theme().editor_font_size, cx),
                Annotations::default(),
                0.,
                false,
                crate::gutter::GutterScale { editor: Editor::editor_metrics(cx).scale, gaps, ..crate::gutter::GutterScale::ONE },
            )
            .without_line_markers(gaps),
            None => GutterLayout::none(),
        }
    }

    /// The height of its lines.
    pub fn line_height(cx: &App) -> f32 {
        Editor::editor_metrics(cx).line_height as f32
    }

    /// The width that shows `document` without wrapping it.
    pub fn width(&self, document: &Document, cx: &App) -> f32 {
        self.gutter(cx).width + Self::text_width(document, COLUMNS_AFTER_TEXT, cx) + f32::from(scrollbar::THICKNESS)
    }

    pub(super) fn text_width(document: &Document, columns_after: f32, cx: &App) -> f32 {
        let columns =
            |line: usize| document.line(line).chars().fold(0, |column, c| crate::line_actions::advance(column, c, document.tab_size()));
        let longest = (0..document.line_count()).map(columns).max().unwrap_or(0);
        let space = Editor::editor_metrics(cx).space_width;
        ((longest as f32 * space).floor() + columns_after * space).floor()
    }

    /// The size of a text field of several lines that shows all of `document` (`EditorTextField.getPreferredSize`).
    pub fn field_size(document: &Document, cx: &App) -> (f32, f32) {
        let width = Self::text_width(document, FIELD_COLUMNS_AFTER_TEXT, cx) + f32::from(scrollbar::THICKNESS);
        (width, document.line_count() as f32 * Self::line_height(cx))
    }

    /// The size of an editor with an error stripe that shows all of `document` and wraps its lines, as a commit message's field
    /// (`EditorSizeManager.getPreferredSize`, which leaves out the columns after the text where lines are wrapped).
    pub fn wrapped_field_size(document: &Document, cx: &App) -> (f32, f32) {
        let width = Self::text_width(document, 0., cx) + f32::from(crate::error_stripe::width(cx));
        (width, document.line_count() as f32 * Self::line_height(cx))
    }

    /// A text field of several lines that can only be read (`EditorTextField` with `setRendererMode`).
    pub fn field(document: Arc<Document>, marks: Vec<RangeHighlighter>, window: &mut Window, cx: &mut Context<Editor>) -> Editor {
        let mut editor = Self { first_line: None, largest_number: 0 }.editor(document, marks, window, cx);
        editor.set_up_as_field(cx);
        editor
    }

    /// The editor of a list's row (`render_snippet`), as `EditorTextFieldCellRenderer.createEditor` makes it.
    pub fn snippet(self, document: Arc<Document>, window: &mut Window, cx: &mut Context<Editor>) -> Editor {
        let mut editor = self.editor(document, Vec::new(), window, cx);
        editor.set_up_as_field(cx);
        editor
    }

    /// A viewer of a declaration, in a popup.
    pub fn definition(document: Arc<Document>, window: &mut Window, cx: &mut Context<Editor>) -> Editor {
        let mut editor = Editor::new(document, window, cx);
        editor.set_kind(EditorKind::Definition, cx);
        editor.set_viewer(true, cx);
        editor.excerpt = Some(Self { first_line: None, largest_number: 0 });
        editor.set_up_as_field(cx);
        editor
    }

    /// The height of `document` in an editor `width` wide.
    pub fn height(&self, document: &Document, width: f32, cx: &App) -> f32 {
        let metrics = Editor::editor_metrics(cx);
        let area = width - self.gutter(cx).width - f32::from(scrollbar::THICKNESS);
        let theme = cx.theme();
        let room = projection::Room::new(area, &metrics, &theme.editor_font(), theme.editor_font_size, cx);
        (projection::wrapped_lines(document, &room, projection::wrap_indent(cx)) as i32 * metrics.line_height) as f32
    }

    /// An editor for it.
    pub fn editor(self, document: Arc<Document>, marks: Vec<RangeHighlighter>, window: &mut Window, cx: &mut Context<Editor>) -> Editor {
        let mut editor = Editor::new(document, window, cx);
        editor.set_kind(EditorKind::Preview, cx);
        editor.set_renderer_mode(cx);
        editor.excerpt = Some(self);
        editor.set_soft_wraps(true, cx);
        editor.set_highlighters(marks, cx);
        editor
    }
}

/// How a list's row shows its lines of a file.
pub struct SnippetLook<'a> {
    /// The row's.
    pub background: Hsla,
    /// The text's, where it isn't the file's.
    pub foreground: Option<Hsla>,
    /// The matches of what was typed, in characters, which are selected.
    pub matches: &'a [std::ops::Range<usize>],
}

impl Editor {
    /// `EditorTextField.setupTextFieldEditor`.
    fn set_up_as_field(&mut self, cx: &mut Context<Self>) {
        self.own_decorations.indent_guides = Some(false);
        self.set_soft_wraps(false, cx);
    }

    /// Its lines in a list's row (`EditorTextFieldCellRenderer.SimpleWithGutterRendererComponent`),
    /// where the pointer doesn't reach them.
    pub fn render_snippet(&mut self, look: SnippetLook, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let gutter = self.gutter(cx);
        let mut frame = self.frame(window, cx);
        let colors = Colors::new(cx.theme(), cx.theme().editor_scheme());
        frame.thumbnail = true;
        frame.colors.gutter_background = look.background;
        frame.colors.line_number_on_caret_row = colors.line_number_on_caret_row;
        frame.colors.text = look.foreground.unwrap_or(colors.text);
        let mut selections: Vec<Span> =
            look.matches.iter().map(|range| (self.position_of(range.start), self.position_of(range.end))).collect();
        frame.selection = selections.pop();
        frame.other_selections = selections;
        // `setCaretsAndSelections` leaves the caret at the last one's end.
        frame.caret = frame.selection.map_or(Position::default(), |(_, end)| end);
        frame.canvas(gutter, true).into_any_element()
    }
}
