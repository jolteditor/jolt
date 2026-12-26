// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/actions/RefactoringQuickListPopupAction.java
// - platform/lang-impl/src/com/intellij/refactoring/actions/RefactoringMenuGroup.kt
// - platform/lang-impl/src/com/intellij/refactoring/actions/BaseRefactoringAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/PopupInMainMenuActionGroup.kt
// - platform/platform-impl/src/com/intellij/ui/popup/ActionStepBuilder.java

//! Refactor This: the refactorings that can be done at the caret, in a list, and which of them the Refactor menus
//! show.

use gpui::{Context, Entity, SharedString, Window};
use jolt_editor::{Editor, Refactorings};
use jolt_ui::PerformAction;
use jolt_ui::list_popup::{self, ListEntry, ListStyle, Numbering};
use jolt_ui::popup_menu::{ActionGroups, ContextMenu, MenuEntry, MenuItem};

use crate::editor_area::EditorArea;

pub(crate) const ACTION: &str = "Refactorings.QuickListPopupAction";

/// `IdeActions.GROUP_REFACTOR`.
const GROUP: &str = "RefactoringMenu";
/// `ActionPlaces.REFACTORING_QUICKLIST`.
const PLACE: &str = "RefactoringQuickList";

/// The refactorings that need support for the language itself, which nothing gives: `BaseRefactoringAction.update`
/// hides them.
pub(crate) const HIDDEN: [&str; 11] = [
    "ChangeSignature",
    "IntroduceParameter",
    "IntroduceParameterObject",
    "ExtractClass",
    "ExtractInclude",
    "ExtractInterface",
    "ExtractSuperclass",
    "ExtractModule",
    "MembersPullUp",
    "MemberPushDown",
    "InvertBoolean",
];

/// Whether the main menu shows a refactoring that can't be done, disabled: Extract hides where no server can do it
/// (`isAvailableForAnyLanguage`), Inline never does.
pub(crate) fn is_shown_disabled(id: &str) -> bool {
    !matches!(id, "IntroduceVariable" | "IntroduceConstant" | "IntroduceField" | "ExtractMethod")
}

/// Copy and Move act on the editor's file (`CopyFilesOrDirectoriesHandler` and `MoveFilesOrDirectoriesHandler`).
pub(crate) fn file_action_text(id: &str) -> Option<&'static str> {
    match id {
        "CopyElement" => Some("Copy File\u{2026}"),
        "Move" => Some("Move File\u{2026}"),
        _ => None,
    }
}

/// The Refactor menu of an editor's popup menu: Rename is beside it, and Extract's items are in it.
pub(crate) fn in_editor_menu(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    let mut found = Vec::new();
    for entry in entries {
        match entry {
            MenuEntry::Item(item) if item.id == "RenameElement" => {}
            MenuEntry::Item(MenuItem { id, submenu: Some(children), .. }) if id == "IntroduceActionsGroup" => found.extend(children),
            entry => found.push(entry),
        }
    }
    // `isOnlyFileActions`.
    if found.iter().all(|entry| matches!(entry, MenuEntry::Separator) || is_file_action(entry)) {
        found.retain(is_file_action);
    }
    let is_line = |entry: &MenuEntry| matches!(entry, MenuEntry::Separator);
    let mut trimmed: Vec<MenuEntry> = Vec::new();
    for entry in found {
        if !is_line(&entry) || trimmed.last().is_some_and(|last| !is_line(last)) {
            trimmed.push(entry);
        }
    }
    if trimmed.last().is_some_and(is_line) {
        trimmed.pop();
    }
    trimmed
}

fn is_file_action(entry: &MenuEntry) -> bool {
    matches!(entry, MenuEntry::Item(item) if file_action_text(&item.id).is_some())
}

/// The list's entries, from the Refactor menu's.
fn entries(menu: Vec<MenuEntry>, refactorings: Refactorings) -> Vec<ListEntry> {
    /// `ActionStepBuilder`'s separator before the next item, with its text.
    fn add(
        menu: Vec<MenuEntry>,
        is_root: bool,
        line: &mut Option<Option<SharedString>>,
        refactorings: Refactorings,
        found: &mut Vec<ListEntry>,
    ) {
        for entry in menu {
            match entry {
                // `postProcessVisibleChildren`: none in groups within.
                MenuEntry::Separator if is_root => *line = Some(None),
                MenuEntry::Separator => {}
                MenuEntry::Header(text) => *line = Some(Some(text)),
                MenuEntry::Item(MenuItem { text, submenu: Some(children), .. }) => {
                    *line = Some(Some(text));
                    add(children, false, line, refactorings, found);
                    *line = Some(None);
                }
                MenuEntry::Item(mut item) => {
                    if let Some(text) = file_action_text(&item.id) {
                        item.text = text.into();
                    } else if refactorings.enabled(&item.id) != Some(true) {
                        continue;
                    }
                    item.set_enabled(true);
                    match line.take() {
                        Some(Some(text)) => found.push(ListEntry::Header(text)),
                        Some(None) if !found.is_empty() => found.push(ListEntry::Separator),
                        _ => {}
                    }
                    found.extend(list_popup::from_menu(vec![MenuEntry::Item(item)]));
                }
            }
        }
    }
    let mut found = Vec::new();
    add(menu, true, &mut None, refactorings, &mut found);
    found
}

/// Shows the list at the caret of `editor`.
pub(crate) fn show(area: &mut EditorArea, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<EditorArea>) {
    let (position, line_top, refactorings) = {
        let editor = editor.read(cx);
        (editor.popup_position(cx), editor.popup_line_top(cx), editor.refactorings(cx))
    };
    let entries = entries(ActionGroups::entries_at(GROUP, PLACE, cx), refactorings);
    let style = ListStyle { numbering: Numbering::Digits, above: Some(line_top.into()), ..ListStyle::default() };
    let choose = |_: &mut EditorArea, id: SharedString, window: &mut Window, cx: &mut Context<EditorArea>| {
        window.dispatch_action(Box::new(PerformAction { id }), cx);
    };
    // RefactoringBundle `refactor.this.title`.
    let title = Some("Refactor This".into());
    ContextMenu::show_list_with(area, |area| &mut area.context_menu, title, entries, position, style, choose, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, submenu: Option<Vec<MenuEntry>>) -> MenuEntry {
        let (id, icon) = (SharedString::from(id.to_owned()), jolt_ui::popup_menu::MenuIcon::None);
        MenuEntry::Item(MenuItem { text: id.clone(), id, shortcut: None, enabled: true, icon, submenu, unported: false })
    }

    fn ids(entries: &[MenuEntry]) -> Vec<&str> {
        let id = |entry: &'_ MenuEntry| match entry {
            MenuEntry::Item(item) => item.id.to_string(),
            MenuEntry::Separator | MenuEntry::Header(_) => "-".into(),
        };
        entries.iter().map(id).map(|id| &*Box::leak(id.into_boxed_str())).collect()
    }

    #[test]
    fn an_editors_menu_has_extract_in_it() {
        let menu = |middle: Vec<MenuEntry>| {
            let mut menu = vec![item("RenameElement", None), MenuEntry::Separator];
            menu.extend(middle);
            menu.extend([MenuEntry::Separator, item("Move", None), item("CopyElement", None), MenuEntry::Separator]);
            menu
        };
        assert_eq!(ids(&in_editor_menu(menu(vec![]))), ["Move", "CopyElement"]);
        let extract =
            item("IntroduceActionsGroup", Some(vec![item("IntroduceVariable", None), MenuEntry::Separator, item("ExtractMethod", None)]));
        let expected = ["IntroduceVariable", "-", "ExtractMethod", "Inline", "-", "Move", "CopyElement"];
        assert_eq!(ids(&in_editor_menu(menu(vec![extract, item("Inline", None)]))), expected);
    }

    #[test]
    fn groups_become_captions() {
        let menu = vec![
            item("RenameElement", None),
            MenuEntry::Separator,
            item("IntroduceActionsGroup", Some(vec![item("IntroduceVariable", None)])),
            item("Inline", None),
            MenuEntry::Separator,
            item("Move", None),
        ];
        let found = entries(menu, Refactorings::default());
        assert!(matches!(found.as_slice(), [ListEntry::Item(item)] if item.id == "Move" && item.text == "Move File\u{2026}"));
    }
}
