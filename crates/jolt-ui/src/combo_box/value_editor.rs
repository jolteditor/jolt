// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaComboBoxUI.java (layoutEditor)
// - platform/platform-impl/src/com/intellij/ui/EditorComboBoxEditor.java

//! What an editable combo box edits its value in (`ComboBoxEditor`).

use std::any::Any;
use std::rc::Rc;

use gpui::{AnyElement, App, Entity, FocusHandle, Focusable as _, IntoElement as _, Pixels, Point, Window};

use crate::text_field::TextField;

/// An editor of one line in an editable box (`EditorComboBoxEditor`'s `EditorTextField`), which another crate has.
pub trait BoxEditor {
    fn text(&self, cx: &App) -> String;
    /// Another text, the caret after it, nothing selected (`setItem`).
    fn set_text(&self, text: &str, cx: &mut App);
    /// Another text, the caret and the selection where they were (`EditorTextField.setText`).
    fn swap_text(&self, text: &str, cx: &mut App);
    fn set_enabled(&self, enabled: bool, cx: &mut App);
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    /// Whether a press at `position` in the window is on it.
    fn covers(&self, position: Point<Pixels>, cx: &App) -> bool;
    fn draw(&self) -> AnyElement;
    /// The insets of its border, above and below and at the sides.
    fn insets(&self) -> (f32, f32);
    /// For its crate to have it back.
    fn as_any(&self) -> &dyn Any;
}

#[derive(Clone)]
pub(super) enum ValueEditor {
    /// `BasicComboBoxEditor`'s borderless text field, a `ComboBox`'s own.
    TextField(Entity<TextField>),
    Editor(Rc<dyn BoxEditor>),
}

impl ValueEditor {
    pub fn text_field(&self) -> Option<&Entity<TextField>> {
        match self {
            Self::TextField(field) => Some(field),
            Self::Editor(_) => None,
        }
    }

    pub fn insets(&self) -> (f32, f32) {
        match self {
            Self::TextField(_) => (0., 0.),
            Self::Editor(editor) => editor.insets(),
        }
    }

    pub fn text(&self, cx: &App) -> String {
        match self {
            Self::TextField(field) => field.read(cx).text().to_owned(),
            Self::Editor(editor) => editor.text(cx),
        }
    }

    /// Puts in an item chosen: a text field's caret goes to its end.
    pub fn set_text(&self, text: &str, cx: &mut App) {
        match self {
            Self::TextField(field) => field.update(cx, |field, cx| {
                field.set_text(text, cx);
                field.move_to_end(cx);
            }),
            Self::Editor(editor) => editor.set_text(text, cx),
        }
    }

    pub fn swap_text(&self, text: &str, cx: &mut App) {
        match self {
            Self::TextField(field) => field.update(cx, |field, cx| field.swap_text(text, cx)),
            Self::Editor(editor) => editor.swap_text(text, cx),
        }
    }

    pub fn set_enabled(&self, enabled: bool, cx: &mut App) {
        match self {
            Self::TextField(field) => field.update(cx, |field, cx| field.set_enabled(enabled, cx)),
            Self::Editor(editor) => editor.set_enabled(enabled, cx),
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::TextField(field) => field.focus_handle(cx),
            Self::Editor(editor) => editor.focus_handle(cx),
        }
    }

    /// `Component.hasFocus`: focused, in the window that has the focus.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        match self {
            Self::TextField(field) => field.read(cx).has_focus(window),
            Self::Editor(editor) => crate::popup_window::contains_focus(&editor.focus_handle(cx), window, cx),
        }
    }

    pub fn covers(&self, position: Point<Pixels>, cx: &App) -> bool {
        match self {
            Self::TextField(field) => field.read(cx).covers(position),
            Self::Editor(editor) => editor.covers(position, cx),
        }
    }

    pub fn draw(&self) -> AnyElement {
        match self {
            Self::TextField(field) => field.clone().into_any_element(),
            Self::Editor(editor) => editor.draw(),
        }
    }
}
