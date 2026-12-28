// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/EditorComboBoxEditor.java
// - platform/platform-impl/src/com/intellij/ui/ComboboxEditorTextField.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaEditorTextFieldBorder.java
// - platform/platform-impl/src/com/intellij/ui/TextFieldWithAutoCompletionListProvider.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/ComboEditorCompletionContributor.java
// - plugins/git4idea/backend/src/ui/ComboBoxWithAutoCompletion.kt

//! Editable combo boxes whose value is edited in an editor (`EditorComboBoxEditor`), and those that suggest their items while
//! typing (`ComboBoxWithAutoCompletion`).

use std::any::Any;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable as _, IntoElement as _, Pixels, Point, SharedString, Window};
use jolt_ui::combo_box::{BoxEditor, ComboBox};

use crate::text_field::field_editor;
use crate::{Editor, EditorEvent, FieldValue, FieldValues, ValuesKind};

/// `DarculaEditorTextFieldBorder.getBorderInsets` in a combo box: 2 above and below, 3 at the sides.
const BORDER_INSETS: (f32, f32) = (2., 3.);

struct ValueEditor {
    editor: Entity<Editor>,
    insets: (f32, f32),
}

impl BoxEditor for ValueEditor {
    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text()
    }

    fn set_text(&self, text: &str, cx: &mut App) {
        self.editor.update(cx, |editor, cx| editor.set_text(text, text.chars().count(), cx));
    }

    fn swap_text(&self, text: &str, cx: &mut App) {
        self.editor.update(cx, |editor, cx| editor.swap_text(text, cx));
    }

    fn set_enabled(&self, enabled: bool, cx: &mut App) {
        // `EditorTextField.setEnabled`.
        self.editor.update(cx, |editor, cx| editor.set_viewer(!enabled, cx));
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }

    fn covers(&self, position: Point<Pixels>, cx: &App) -> bool {
        self.editor.read(cx).painted_bounds().contains(&position)
    }

    fn draw(&self) -> AnyElement {
        self.editor.clone().into_any_element()
    }

    fn insets(&self) -> (f32, f32) {
        self.insets
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// An editable box that shows `text`, edited in an editor without a border (`EditorComboBoxEditor`'s
/// `ComboboxEditorTextField`).
pub fn box_with_editor(items: Vec<SharedString>, text: &str, window: &mut Window, cx: &mut Context<ComboBox>) -> ComboBox {
    box_with(items, text, (0., 0.), window, cx)
}

/// An editable box that shows `text`, edited in an `EditorTextField`, which has its border there too
/// (`ComboBoxCompositeEditor`).
pub fn box_with_editor_field(items: Vec<SharedString>, text: &str, window: &mut Window, cx: &mut Context<ComboBox>) -> ComboBox {
    box_with(items, text, BORDER_INSETS, window, cx)
}

fn box_with(items: Vec<SharedString>, text: &str, insets: (f32, f32), window: &mut Window, cx: &mut Context<ComboBox>) -> ComboBox {
    let editor = field_editor(text, window, cx);
    cx.observe(&editor, |_, _, cx| cx.notify()).detach();
    ComboBox::editable_in(Rc::new(ValueEditor { editor, insets }), items, text, cx)
}

/// The editor in a box made with one.
pub fn editor_of(combo: &Entity<ComboBox>, cx: &App) -> Option<Entity<Editor>> {
    combo.read(cx).box_editor()?.as_any().downcast_ref::<ValueEditor>().map(|editor| editor.editor.clone())
}

/// Has the items of a box with an editor offered when suggestions are asked for in it (`StringComboboxEditor`). `on_settings`
/// opens the settings of the list, which its menu has.
pub fn offer_items(combo: &Entity<ComboBox>, on_settings: impl Fn(&'static str, &mut App) + 'static, cx: &mut App) {
    complete_with_items(combo, |text| text, ValuesKind::Items, on_settings, cx);
}

/// Has the items suggested for what is `typed`, and gives the editor.
fn complete_with_items(
    combo: &Entity<ComboBox>,
    typed: fn(&str) -> &str,
    kind: ValuesKind,
    on_settings: impl Fn(&'static str, &mut App) + 'static,
    cx: &mut App,
) -> Option<Entity<Editor>> {
    let editor = editor_of(combo, cx)?;
    let items = combo.downgrade();
    let values = Rc::new(move |cx: &App| {
        let Some(combo) = items.upgrade() else { return Vec::new() };
        combo.read(cx).items().iter().cloned().map(FieldValue::from).collect()
    });
    editor.update(cx, |editor, _| editor.set_completion_values(Some(Rc::new(FieldValues { values, typed, kind }))));
    cx.subscribe(&editor, move |_, event, cx| {
        if let EditorEvent::OpenSettings(page) = event {
            on_settings(page, cx);
        }
    })
    .detach();
    Some(editor)
}

/// `getCompletionPrefix`: what is typed since the last blank.
fn since_blank(before: &str) -> &str {
    before.rsplit([' ', '\n']).next().unwrap_or_default()
}

/// Has the items of a box with an editor suggested as text is typed in it. `on_settings` opens the settings of the list,
/// which its menu has.
pub fn suggest_items(combo: &Entity<ComboBox>, on_settings: impl Fn(&'static str, &mut App) + 'static, cx: &mut App) {
    let requested = combo.downgrade();
    // The box's own list goes.
    let kind = ValuesKind::One { on_request: Rc::new(move |cx| drop(requested.update(cx, |combo, cx| combo.close_list(cx)))) };
    let Some(editor) = complete_with_items(combo, since_blank, kind, on_settings, cx) else { return };
    let pressed = editor.downgrade();
    combo.update(cx, |combo, _| {
        combo.set_completed(move |cx| {
            let pressed = pressed.clone();
            cx.defer(move |cx| drop(pressed.update(cx, |editor, cx| editor.hide_suggestions(cx))));
        });
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{AppContext as _, TestAppContext, WindowHandle};

    use super::*;
    use jolt_ui::PerformAction;

    fn open(
        cx: &mut TestAppContext,
        text: &'static str,
        items: &[&'static str],
    ) -> (WindowHandle<ComboBox>, Entity<ComboBox>, Entity<Editor>) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let items = items.iter().copied().map(SharedString::from).collect();
        let window = cx.add_window(|window, cx| box_with_editor_field(items, text, window, cx));
        let combo = window.root(cx).unwrap();
        let editor = cx.update(|cx| editor_of(&combo, cx)).expect("its editor");
        window.update(cx, |combo, window, cx| (window.activate_window(), window.focus(&combo.focus_handle(cx), cx))).unwrap();
        (window, combo, editor)
    }

    /// The text and the list once `step` is done.
    fn after(
        cx: &mut TestAppContext,
        window: WindowHandle<ComboBox>,
        editor: &Entity<Editor>,
        step: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>),
    ) -> (String, String) {
        // Not through the box, which the editor reads.
        cx.update_window(window.into(), |_, window, cx| editor.update(cx, |editor, cx| step(editor, window, cx))).unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(500));
        }
        editor.read_with(cx, |editor, _| {
            let shown = editor.completion_state().map(|(items, _)| items.into_iter().map(|(text, _)| text.to_string()).collect::<Vec<_>>());
            (editor.text(), shown.unwrap_or_default().join(" "))
        })
    }

    fn typed(text: &'static str) -> impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) {
        move |editor, window, cx| text.chars().for_each(|c| editor.type_text(&c.to_string(), window, cx))
    }

    fn does(id: &'static str) -> impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) {
        move |editor, window, cx| editor.perform(&PerformAction { id: id.into() }, window, cx)
    }

    fn shows(text: &str, list: &str) -> (String, String) {
        (text.to_owned(), list.to_owned())
    }

    #[gpui::test]
    fn a_branch_field_suggests_branches(cx: &mut TestAppContext) {
        let (window, combo, editor) = open(cx, "", &["master", "feature/login", "feature/logout"]);
        cx.update(|cx| suggest_items(&combo, |_, _| {}, cx));
        // Nothing for an empty text, asked for or not.
        assert_eq!(after(cx, window, &editor, does("CodeCompletion")), shows("", ""));
        assert_eq!(after(cx, window, &editor, typed("LOG")), shows("LOG", "feature/login feature/logout"));
        assert_eq!(after(cx, window, &editor, typed("o")), shows("LOGo", "feature/logout"));
        assert_eq!(
            after(cx, window, &editor, |editor, window, cx| editor.choose_with(false, None, false, window, cx)),
            shows("feature/logout", "")
        );
        // What is chosen changes nothing more, what is typed on has the list back.
        assert_eq!(after(cx, window, &editor, typed(" m")), shows("feature/logout m", "master"));
        assert_eq!(after(cx, window, &editor, does("EditorEscape")), shows("feature/logout m", ""));
        assert_eq!(after(cx, window, &editor, does("CodeCompletion")), shows("feature/logout m", "master"));
    }

    #[gpui::test]
    fn a_names_box_offers_its_items_when_asked(cx: &mut TestAppContext) {
        let (window, combo, editor) = open(cx, "notes.txt", &["notes.txt"]);
        cx.update(|cx| offer_items(&combo, |_, _| {}, cx));
        assert_eq!(after(cx, window, &editor, |editor, _, cx| editor.set_text("", 0, cx)), shows("", ""));
        // The only one isn't put in where nothing is typed.
        assert_eq!(after(cx, window, &editor, does("CodeCompletion")), shows("", "notes.txt"));
        assert_eq!(after(cx, window, &editor, does("EditorEscape")), shows("", ""));
        assert_eq!(after(cx, window, &editor, typed("no")), shows("no", ""));
        assert_eq!(after(cx, window, &editor, does("CodeCompletion")), shows("notes.txt", ""));
        // It takes the place of what is behind the caret too.
        assert_eq!(after(cx, window, &editor, |editor, _, cx| editor.set_text(".tx-old", 3, cx)), shows(".tx-old", ""));
        assert_eq!(after(cx, window, &editor, does("CodeCompletion")), shows(".tx-old", "notes.txt"));
        assert_eq!(
            after(cx, window, &editor, |editor, window, cx| editor.choose_with(false, None, false, window, cx)),
            shows("notes.txt", "")
        );
    }

    #[gpui::test]
    fn a_box_that_is_not_edited_keeps_only_its_items(cx: &mut TestAppContext) {
        let (window, combo, editor) = open(cx, "master", &["master", "main"]);
        cx.update(|cx| suggest_items(&combo, |_, _| {}, cx));
        let mut switched = |text: &str| {
            editor.update(cx, |editor, cx| editor.set_text(text, 0, cx));
            combo.update(cx, |combo, cx| combo.set_editable(false, cx));
            window.update(cx, |_, window, _| window.refresh()).unwrap();
            cx.run_until_parked();
            combo.update(cx, |combo, cx| combo.set_editable(true, cx));
            editor.read_with(cx, |editor, _| (editor.text(), editor.caret_offset()))
        };
        assert_eq!(switched("main"), ("main".to_owned(), 4));
        assert_eq!(switched("0e196c8f"), (String::new(), 0));
    }

    #[gpui::test]
    fn another_value_leaves_the_caret_where_it_was(cx: &mut TestAppContext) {
        let (_, combo, editor) = open(cx, "master", &["master", "feature/login"]);
        let mut value = |caret: usize, text: &str| {
            editor.update(cx, |editor, cx| editor.set_text("master", caret, cx));
            combo.update(cx, |combo, cx| combo.set_value(text, cx));
            editor.read_with(cx, |editor, _| (editor.text(), editor.caret_offset()))
        };
        assert_eq!(value(6, "feature/login"), ("feature/login".to_owned(), 13));
        assert_eq!(value(3, "feature/login"), ("feature/login".to_owned(), 3));
        assert_eq!(value(5, "abc"), ("abc".to_owned(), 3));
    }
}
