// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/InsertPathAction.java.

//! The context menu of a text field that a path may be part of, whose one item puts a path from the system's chooser in place of what
//! is selected.

use gpui::{App, Context, Div, Entity, InteractiveElement as _, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Window};
use jolt_util::machine_path::MachinePath;

use crate::browse_field::{Browse, choose_paths, initial_folder};
use crate::files::{self, FileKind};
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use crate::text_field::{TextField, TextFieldKey};

const INSERT: &str = "InsertPath";
/// `InsertPathAction.CTRL_F`, on macOS too.
const SHORTCUT: &str = "ctrl-f";

/// Has a path chosen, at first where the selected text says, and puts it in place of that (`actionPerformed`).
pub fn insert_path(field: &Entity<TextField>, what: Browse, window: &mut Window, cx: &mut App) {
    let selected = field.read(cx).selected_text();
    let directory = Some(MachinePath::new(&selected)).filter(|path| files::kind(path, cx) != FileKind::Missing);
    let directory = directory.and_then(|path| initial_folder(path, cx));
    let field = field.clone();
    choose_paths(what, false, None, directory, window, cx, move |paths, _, cx| {
        if let Some(path) = paths.first() {
            field.update(cx, |field, cx| field.type_text(&path.display().to_string(), cx));
        }
    });
}

/// Gives `element`, which has `field` in it, the menu and its item's shortcut (`InsertPathAction.addTo`).
pub fn install(element: Div, field: &Entity<TextField>, what: Browse, window: &mut Window, cx: &mut App) -> Div {
    let menu = window.use_keyed_state(("path-insertion", field.entity_id()), cx, |_, _| ContextMenu::default());
    let shown = menu.read(cx).render(window);
    let [by_menu, by_binding, by_key] = [0; 3].map(|_| field.clone());
    element
        .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
            let text = ActionTexts::message("messages.UIBundle", "insert.file.path.to.text.action.name", &[], cx);
            let shortcut = crate::keymap_text::shortcut_text(&[(true, false, false, false, "f")]);
            let item = MenuItem { shortcut: Some(shortcut.into()), ..MenuItem::new(INSERT, text.unwrap_or("Insert Path".into())) };
            let field = by_menu.clone();
            let chosen = move |_: &mut ContextMenu, _, window: &mut Window, cx: &mut Context<ContextMenu>| {
                insert_path(&field, what, window, cx);
            };
            let at = event.position;
            menu.update(cx, |menu, cx| ContextMenu::show(menu, |menu| menu, vec![MenuEntry::Item(item)], at, chosen, window, cx));
            cx.stop_propagation();
        })
        // The field has the key for its caret on macOS.
        .capture_action(move |key: &TextFieldKey, window, cx| {
            if key.key == SHORTCUT {
                insert_path(&by_binding, what, window, cx);
                cx.stop_propagation();
            }
        })
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "f" && event.keystroke.modifiers == gpui::Modifiers::control() {
                insert_path(&by_key, what, window, cx);
                cx.stop_propagation();
            }
        })
        .children(shown)
}

#[cfg(test)]
mod tests {

    use gpui::{AppContext as _, IntoElement, Modifiers, Render, Styled as _, TestAppContext, div, point, px};

    use super::*;
    use crate::expandable_field::{ExpandableField, Parts};

    struct Page(Entity<TextField>);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(ExpandableField::new(self.0.clone(), 200., Parts::Spaces).inserts_paths(Browse::Any))
        }
    }

    #[gpui::test]
    fn a_path_goes_in_place_of_the_selected_text(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (page, mut cx) = cx.add_window_view(|_, cx| Page(cx.new(TextField::new)));
        let cx = &mut cx;
        let field = page.read_with(cx, |page, _| page.0.clone());
        field.update(cx, |field, cx| {
            field.set_text("run --in here", cx);
            field.select_range(9, 13, cx);
        });
        cx.update(|window, cx| TextField::focus(&field, window, cx));
        cx.run_until_parked_with_frame();
        let text = |cx: &gpui::VisualTestContext| field.read_with(cx, |field, _| field.text().to_owned());
        cx.simulate_keystrokes("ctrl-f");
        cx.run_until_parked_with_frame();
        cx.platform().simulate_path_prompt_response(|options| {
            assert!(options.files && !options.multiple);
            Some(vec![std::path::PathBuf::from("/a/folder")])
        });
        cx.run_until_parked_with_frame();
        assert_eq!(text(cx), "run --in /a/folder");
        // The menu opens over it, and leaves the text to its item.
        cx.simulate_mouse_down(point(px(60.), px(14.)), MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        assert_eq!((text(cx).as_str(), cx.platform().did_prompt_for_paths()), ("run --in /a/folder", false));
    }
}
