// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/GotoLineAction.java
// - platform/platform-impl/src/com/intellij/ide/util/GotoLineNumberDialog.java
// - platform/platform-impl/src/com/intellij/ide/util/EditorGotoLineNumberDialog.java

//! The Go to Line:Column dialog: `line`, `line:column`, `:column`, or `+N` and `-N` for lines from the caret's.

use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement, Pixels, Render, SharedString, Size, Styled, Window,
    div, px, size,
};
use jolt_editor::Editor;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form::{BorderedField, field_height};
use jolt_ui::gui_form::{Rectangle, label, label_size, place};
use jolt_ui::text_field::TextField;
use regex::Regex;

use crate::main_menu::message;

/// The insets around the label and the field (`JBUI.insets(4, 0, 8, 8)`).
const TOP: i32 = 4;
const BOTTOM: i32 = 8;
const RIGHT: i32 = 8;
/// `MyTextField.getPreferredSize`.
const FIELD_WIDTH: i32 = 200;
/// A `JTextField`'s least width: `TextField.minimumSize` and its insets.
const FIELD_LEAST_WIDTH: i32 = 49;

struct GotoLineDialog {
    label: SharedString,
    field: Entity<TextField>,
}

/// Asks where to go in `editor` (`GotoLineAction`), its caret's place given.
pub(crate) fn show(editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
    let (line, column) = editor.read(cx).caret_in_columns();
    let dialog = cx.new(|cx| {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&format!("{}:{}", line + 1, column + 1), cx);
            field.select_all(cx);
            field
        });
        GotoLineDialog { label: message("messages.IdeBundle", "label.line.column", &[], cx).into(), field }
    });
    let label = label_size(&dialog.read(cx).label, window, cx).width;
    let height = TOP as f32 + field_height(cx) + BOTTOM as f32;
    let content_size = |field: i32| size((label + RIGHT + field + RIGHT) as f32, height);
    let field = dialog.read(cx).field.clone();
    let editor = editor.clone();
    // `doOKAction`: OK does nothing while the text says no place.
    let go = move |result: DialogResult, _: &mut Window, cx: &mut App| {
        if result != DialogResult::Button(1) {
            return true;
        }
        let place = place_in(field.read(cx).text(), editor.read(cx));
        if let Some((line, column)) = place {
            editor.update(cx, |editor, cx| editor.go_to_line(line, column, cx));
        }
        place.is_some()
    };
    let options = DialogOptions {
        content_min_size: Some(content_size(FIELD_LEAST_WIDTH)),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        focus: Some(dialog.read(cx).field.focus_handle(cx)),
        before_close: Some(Rc::new(go)),
        ..DialogOptions::new(
            message("messages.IdeBundle", "dialog.title.go.to.line.column", &[], cx),
            dialog.clone(),
            content_size(FIELD_WIDTH),
        )
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

/// `EditorGotoLineNumberDialog.getCoordinates`.
fn place_in(text: &str, editor: &Editor) -> Option<(usize, usize)> {
    coordinates(text, editor.caret_in_columns().0).or_else(|| relative(text).map(|lines| (editor.line_from_caret(lines), 0)))
}

/// `GotoLineNumberDialog.getCoordinates`: the line, the caret's `current` one if none is given, and the column, both from 0.
fn coordinates(text: &str, current: usize) -> Option<(usize, usize)> {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d+)?\s*(?:[,:]?\s*(\d+)?)?\s*$").unwrap());
    let found = PLACE.captures(text)?;
    // `StringUtil.parseInt`: a number that is too large is none.
    let number = |group: usize| found.get(group).and_then(|digits| digits.as_str().parse::<i32>().ok()).map(|number| number as usize);
    let line = number(1).unwrap_or(current + 1).checked_sub(1)?;
    Some((line, number(2).unwrap_or(0).saturating_sub(1)))
}

/// `relativeNumberPattern`.
fn relative(text: &str) -> Option<i32> {
    let text = text.trim();
    text.starts_with(['+', '-']).then(|| text.parse().ok()).flatten()
}

impl Render for GotoLineDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: Size<Pixels>, window, cx| this.render_at(f32::from(area.width) as i32, window, cx)))
    }
}

impl GotoLineDialog {
    /// The `GridBagLayout`'s row, the field as wide as the label leaves it.
    fn render_at(&mut self, width: i32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let height = field_height(cx) as i32;
        let label_width = label_size(&self.label, window, cx).width;
        let x = label_width + RIGHT;
        let field = Rectangle { x, y: TOP, width: width - x - RIGHT, height };
        div()
            .relative()
            .w(px(width as f32))
            .h_full()
            .children(label(self.label.clone(), Some(Rectangle { x: 0, y: TOP, width: label_width, height }), cx))
            .children(place(Some(field), BorderedField::new(self.field.clone(), field.width as f32)))
    }
}

#[cfg(test)]
mod tests {
    use super::{coordinates, relative};

    #[test]
    fn reads_lines_and_columns() {
        assert_eq!(coordinates("4:6", 0), Some((3, 5)));
        assert_eq!(coordinates(" 4 , 6 ", 0), Some((3, 5)));
        assert_eq!(coordinates("4 6", 0), Some((3, 5)));
        assert_eq!(coordinates("7", 0), Some((6, 0)));
        assert_eq!(coordinates(":2", 5), Some((5, 1)));
        assert_eq!(coordinates("", 5), Some((5, 0)));
        assert_eq!(coordinates("99999999999", 5), Some((5, 0)));
        assert_eq!(coordinates("0", 0), None);
        assert_eq!(coordinates("+3", 0), None);
        assert_eq!(coordinates("4:6:8", 0), None);
    }

    #[test]
    fn reads_lines_from_the_caret() {
        assert_eq!(relative(" +3 "), Some(3));
        assert_eq!(relative("-12"), Some(-12));
        assert_eq!(relative("- 1"), None);
        assert_eq!(relative("3"), None);
        assert_eq!(relative("+"), None);
    }
}
