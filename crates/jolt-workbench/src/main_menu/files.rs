// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleReadOnlyAttributeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CloseEditorsActionBase.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AddBomAction.java
// - platform/lang-impl/src/com/intellij/refactoring/actions/RenameFileAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/RemoveBomAction.java
// - platform/editor-ui-ex/src/com/intellij/codeStyle/AbstractConvertLineSeparatorsAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ShowFilePathAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/SelectInAction.java
// - platform/projectView/shared/src/actions/SelectFileActionServiceImpl.kt
// - platform/diff-impl/src/com/intellij/diff/actions/CompareFilesAction.java
// - platform/diff-impl/src/com/intellij/diff/actions/CompareFileWithEditorAction.java
// - plugins/git4idea/backend/src/actions/GitFileActionGroup.kt

//! The main menu's actions on files and on the editor's tabs.

use gpui::App;
use jolt_editor::document::{Endings, FileFormat};
use jolt_ui::popup_menu::{MenuEntry, MenuItem};
use jolt_util::machine_path::MachinePathBuf;

use super::{MainMenuContext, MenuPresentation, message};
use crate::layout_code::Step;
use crate::tab_navigation::TabStep;

/// What the actions on files see: the files selected in the Project view while it has the focus, else the selected
/// editor's (`VIRTUAL_FILE_ARRAY`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FileState {
    pub paths: Vec<MachinePathBuf>,
    /// How many of them are folders, and read-only.
    pub folders: usize,
    pub read_only: usize,
    /// Whether they can be copied and moved together.
    pub can_copy: bool,
    pub can_move: bool,
    pub in_editor: bool,
    /// Whether they are selected where files are copied, moved and deleted: in the Project view or the navigation bar.
    pub has_operations: bool,
    /// A single file's, once it is open.
    pub format: Option<FileFormat>,
    /// The selected editor's file.
    pub editor: Option<MachinePathBuf>,
    pub annotated: bool,
    /// The bookmark that actions are on, the actions that have one to go to, and the bookmarks' signs.
    pub bookmark: crate::bookmarks::BookmarkState,
    pub bookmark_targets: Vec<&'static str>,
    pub signs: Vec<crate::bookmarks::BookmarkType>,
    /// While the Project view has the focus, whether it follows the editor (`ProjectView.AutoscrollFromSource`).
    pub project_view_follows: Option<bool>,
    /// Whether files were copied or cut (`CopyPasteManager`'s contents for the Project view).
    pub can_paste: bool,
    /// What Reformat Code and Optimize Imports can do to them, unless they are the editor's.
    pub layout_actions: Vec<Step>,
}

/// What the actions on the selected editor tab see.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TabsState {
    /// The tabs beside it, itself included.
    pub count: usize,
    /// Whether some of them aren't pinned, and whether such ones come before and after it.
    pub unpinned: bool,
    pub before: bool,
    pub after: bool,
    /// Whether some of them that aren't pinned have no changes in version control, and are read-only.
    pub unmodified: bool,
    pub read_only: bool,
    /// The tabs are at a side.
    pub vertical: bool,
    /// Whether a closed tab can open again.
    pub has_closed: bool,
    pub preview: bool,
    pub pinned: bool,
    /// It can't be in two groups (`FileEditorManagerImpl.forbidSplitFor`).
    pub is_single: bool,
    pub split: bool,
    /// How many groups of tabs there are (`EditorsSplitters.getSplitCount`).
    pub groups: usize,
    pub has_pins: bool,
    /// The tabs don't fit.
    pub overflows: bool,
    /// A tool window has the focus, so that nothing says which group the actions are for (`EditorWindow.DATA_KEY`).
    pub outside: bool,
    /// Whether the group is in a splitter whose divider moves sideways, and up or down.
    pub stretches: [bool; 2],
    /// Whether the group can be maximized among the others, or the room be given back.
    pub maximizes: Option<bool>,
}

/// The actions that a group of tabs must have the focus for (`SplitAction`, `SplitterAction`, `TabListAction`, `StretchSplitAction`,
/// `MaximizeEditorInSplitAction`).
pub(crate) const NEEDS_EDITOR: [&str; 14] = [
    "SplitVertically",
    "SplitHorizontally",
    "MoveTabRight",
    "MoveTabDown",
    "TabList",
    "ChangeSplitOrientation",
    "Unsplit",
    "NextSplitter",
    "PrevSplitter",
    "StretchSplitToTop",
    "StretchSplitToLeft",
    "StretchSplitToBottom",
    "StretchSplitToRight",
    "MaximizeEditorInSplit",
];

impl FileState {
    /// The file whose state in version control the actions are on: the first of them, or the editor's.
    pub(super) fn subject(&self) -> Option<&MachinePathBuf> {
        self.paths.first().or(self.editor.as_ref())
    }
}

impl TabsState {
    /// Whether an action on tabs is enabled; none for another.
    pub fn enabled(&self, id: &str) -> Option<bool> {
        Some(match id {
            _ if self.outside && NEEDS_EDITOR.contains(&id) => false,
            _ if let Some(step) = TabStep::of(id) => step.is_enabled(self.count),
            "StretchSplitToLeft" | "StretchSplitToRight" => self.stretches[0],
            "StretchSplitToTop" | "StretchSplitToBottom" => self.stretches[1],
            "MaximizeEditorInSplit" => self.maximizes.is_some(),
            "NextSplitter" | "PrevSplitter" => self.split,
            "CloseContent" | "CloseAllEditors" | "PinActiveEditorTab" => self.count > 0,
            "SplitVertically" | "SplitHorizontally" => self.count > 0 && !self.is_single,
            // `CloseAllEditorsButActiveAction`.
            "CloseAllEditorsButActive" | "MoveTabRight" | "MoveTabDown" => self.count > 1,
            "CloseAllUnmodifiedEditors" => self.unmodified,
            "CloseAllUnpinnedEditors" => self.unpinned,
            "CloseAllToTheLeft" => self.before,
            "CloseAllToTheRight" => self.after,
            "CloseAllReadonly" => self.read_only,
            "OpenEditorInOppositeTabGroup" => self.split && !self.is_single,
            "MoveEditorToOppositeTabGroup" | "ChangeSplitOrientation" | "Unsplit" | "UnsplitAll" => self.split,
            "KeepTabOpen" => self.preview,
            // `TabListAction`.
            "TabList" => self.overflows,
            "ReopenClosedTab" => self.has_closed,
            _ => return None,
        })
    }

    /// The text of an action whose text depends on them (`CloseEditorsActionBase.getPresentationText`, `PinActiveTabAction`,
    /// `CloseAllEditorsToTheLeftAction.getAlternativeTextKey`).
    pub fn text(&self, id: &str, cx: &App) -> Option<String> {
        let key = match (id, self.split && !self.outside) {
            ("MaximizeEditorInSplit", _) if self.outside => return None,
            ("MaximizeEditorInSplit", _) => match self.maximizes? {
                true => "action.maximize.editor",
                false => "action.normalize.splits",
            },
            ("PinActiveEditorTab", _) if self.pinned => "action.unpin.tab",
            ("PinActiveEditorTab", _) => "action.pin.tab",
            ("CloseAllEditors", true) => "action.close.all.editors.in.tab.group",
            ("CloseAllUnmodifiedEditors", true) => "action.close.all.unmodified.editors.in.tab.group",
            ("CloseAllUnmodifiedEditors", false) => "action.close.all.unmodified.editors",
            ("CloseAllUnpinnedEditors", true) => "action.close.all.unpinned.editors.in.tab.group",
            ("CloseAllUnpinnedEditors", false) => "action.close.all.unpinned.editors",
            ("CloseAllReadonly", true) => "action.close.all.readonly.editors.in.tab.group",
            ("CloseAllReadonly", false) => "action.close.all.readonly.editors",
            ("CloseAllToTheLeft", _) if self.vertical => "action.close.all.editors.above",
            ("CloseAllToTheRight", _) if self.vertical => "action.close.all.editors.below",
            _ => return None,
        };
        Some(message("messages.IdeBundle", key, &[], cx)).filter(|text| !text.is_empty())
    }

    pub(super) fn present(&self, id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
        let mut item = MenuPresentation::new(text, self.enabled(id)?);
        if let Some(text) = self.text(id, cx) {
            item.text = text;
        }
        match id {
            "ReopenClosedTab" | "TabList" | "SplitVertically" | "SplitHorizontally" | "MoveTabRight" | "MoveTabDown" => {
                item.visible = item.enabled
            }
            // `PinActiveTabAction`.
            "PinActiveEditorTab" => (item.visible, item.checked) = (item.enabled, self.pinned),
            // They are for more than one group of tabs only.
            "MoveEditorToOppositeTabGroup" | "OpenEditorInOppositeTabGroup" => item.visible = item.enabled,
            _ => {}
        }
        Some(item)
    }
}

/// The line separators' actions.
pub(crate) fn separator_of(id: &str) -> Option<Endings> {
    Some(match id {
        "ConvertToWindowsLineSeparators" => Endings::Crlf,
        "ConvertToUnixLineSeparators" => Endings::Lf,
        "ConvertToMacLineSeparators" => Endings::Cr,
        _ => return None,
    })
}

impl FileState {
    fn files(&self) -> usize {
        self.paths.len() - self.folders
    }

    pub(super) fn present(&self, id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
        let count = self.paths.len();
        if let Some(separator) = separator_of(id) {
            // `ApplicationBundle.combobox.crlf…` after `LineSeparator.toString`.
            let key = match separator {
                Endings::Crlf => "combobox.crlf.windows",
                Endings::Cr => "combobox.crlf.mac",
                _ => "combobox.crlf.unix",
            };
            let name = message("messages.ApplicationBundle", key, &[], cx);
            let other = count > 1 || count == 1 && self.format.is_none_or(|format| format.endings != separator);
            return Some(MenuPresentation::new(format!("{} - {name}", separator.label()), other));
        }
        let mut item = MenuPresentation::new(text, true);
        match id {
            _ if let Some(step) = Step::of(id).filter(|_| !self.in_editor) => item.enabled = self.layout_actions.contains(&step),
            "ToggleReadOnlyAttribute" => {
                item.enabled = count > 0;
                item.visible = item.enabled;
                let key = match (self.files(), self.folders) {
                    _ if self.read_only > 0 && self.read_only < count => "action.ToggleReadOnlyAttribute.text",
                    (_, 0) => "action.ToggleReadOnlyAttribute.files",
                    (0, _) => "action.ToggleReadOnlyAttribute.dirs",
                    _ => "action.ToggleReadOnlyAttribute.mixed",
                };
                let [read_only, writable, files, folders] =
                    [self.read_only, count - self.read_only, self.files(), self.folders].map(|count| count.to_string());
                item.text = message("messages.ActionsBundle", key, &[&read_only, &writable, &files, &folders], cx);
            }
            "AddBom" => {
                item.enabled = count == 1 && self.folders == 0 && self.format.is_none_or(FileFormat::can_have_bom);
            }
            "RemoveBom" => item.enabled = self.folders > 0 || self.format.is_some_and(|format| format.bom),
            crate::scratches::NEW_BUFFER | crate::scratches::SHOW_FILES => {}
            crate::scratches::CHANGE_LANGUAGE => match crate::scratches::change_language_text(&self.paths, cx) {
                Some(text) => item.text = text,
                None => return Some(MenuPresentation::hidden()),
            },
            // `RenameFileAction`: for a file that can be written.
            "RenameFile" => {
                item.enabled = self.files() == 1 && self.folders == 0 && self.read_only == 0;
                item.visible = item.enabled;
            }
            // `SelectInContextImpl.createContext`, `ShowFilePathAction.getFile`: with a file, and with a single one.
            "SelectIn" => {
                item.enabled = count > 0;
                item.visible = item.enabled;
            }
            crate::file_path_popup::ACTION => {
                item.enabled = count == 1 && self.paths.iter().all(|path| path.as_local().is_some());
                item.visible = item.enabled;
            }
            // `SelectFileActionServiceImpl.update`.
            crate::workbench::SELECT_IN_PROJECT_VIEW => {
                if let Some(follows) = self.project_view_follows {
                    (item.enabled, item.visible) = (self.editor.is_some(), !follows);
                    item.text = crate::workbench::select_opened_file_text(cx);
                } else {
                    item.enabled = count > 0;
                    item.visible = item.enabled;
                }
            }
            // For files chosen in a view of files only.
            "OpenInRightSplit" => {
                item.enabled = !self.in_editor && self.files() == 1 && self.folders == 0;
                item.visible = item.enabled;
            }
            "CompareFileWithEditor" => {
                let file = self.paths.first().filter(|_| !self.in_editor && self.files() == 1 && self.folders == 0);
                item.visible = file.is_some() && self.editor.is_some() && file != self.editor.as_ref();
                (item.enabled, item.unported) = (false, true);
            }
            "CompareTwoFiles" => {
                let key = match (count, self.folders) {
                    (1, _) => "action.compare.with.text",
                    (2 | 3, 0) => "action.compare.files.text",
                    (2 | 3, folders) if folders == count => "action.CompareDirs.text",
                    (2 | 3, _) => "action.compare.text",
                    _ => "action.compare.files.text",
                };
                item.text = message("messages.ActionsBundle", key, &[], cx);
                item.enabled = self.has_operations && count == 1;
                item.unported = !item.enabled;
            }
            // `CopyAction` and others with the Project view's providers (`CopyPasteDelegator`, `DeleteProvider`).
            "$Copy" | "$Cut" | "$Delete" if self.has_operations && count > 0 => {}
            "$Paste" if self.has_operations && count > 0 => item.enabled = self.can_paste,
            // `RenameElementAction`, `MoveAction` and `CopyElementAction` on a file or a folder.
            "RenameElement" if self.has_operations && count > 0 => item.enabled = count == 1,
            "Move" | "CopyElement" if self.has_operations && count > 0 => {
                item.enabled = if id == "Move" { self.can_move } else { self.can_copy };
                item.text = crate::workbench::action_text(id, count - self.folders, self.folders).into();
            }
            // `FindInPathAction`: in any project.
            "FindInPath" | "ReplaceInPath" => {}
            "BookmarkOpenTabs" => item.enabled = self.editor.is_some(),
            "ShowTypeBookmarks" => item.enabled = !self.signs.is_empty(),
            "GotoNextBookmark" | "GotoPreviousBookmark" | "GotoNextBookmarkInEditor" | "GotoPreviousBookmarkInEditor" => {
                item.enabled = self.bookmark_targets.contains(&id);
            }
            _ if crate::bookmarks::is_action(id) => match self.bookmark.present(id, false, cx) {
                Some((text, enabled)) => (item.text, item.enabled) = (text.unwrap_or(item.text), enabled),
                None => (item.visible, item.enabled) = (false, false),
            },
            _ => {
                let sign = crate::bookmarks::sign_of(id, "GotoBookmark")?;
                item.enabled = self.signs.contains(&sign);
                item.visible = item.enabled;
            }
        }
        Some(item)
    }

    /// The text of the group of Git's actions on the files.
    pub(super) fn git_group_text(&self, cx: &App) -> String {
        const BUNDLE: &str = "messages.GitBundle";
        let count = self.paths.len().min(2).to_string();
        match self.paths.first() {
            Some(first) if !self.in_editor => {
                let key = if crate::files::is_folder(first, cx) { "action.selected.directory.text" } else { "action.selected.file.text" };
                message(BUNDLE, key, &[&count], cx)
            }
            _ => message("messages.VcsBundle", "group.mainmenu.vcs.current.file.text", &[], cx),
        }
    }
}

/// Git's actions on the current file, which the workbench runs for the main menu.
const GIT_FILE_ACTIONS: [&str; 10] = [
    "CheckinFiles",
    "Git.Add",
    "Git.RemoveFromVcs",
    "Annotate",
    "Compare.SameVersion",
    "Compare.Selected",
    "Git.CompareWithBranch",
    "Vcs.ShowTabbedFileHistory",
    "Vcs.ShowHistoryForBlock",
    "ChangesView.Revert",
];

impl MainMenuContext {
    /// One of Git's actions on the current file.
    pub(super) fn present_git_file_action(&self, id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
        if !GIT_FILE_ACTIONS.contains(&id) {
            return None;
        }
        let has_files = !self.window.files.paths.is_empty();
        // `TabbedShowHistoryAction` takes the editor's file where there are no others, and says so.
        if let Some(file) = self.file.as_ref().filter(|_| !has_files && id == "Vcs.ShowTabbedFileHistory") {
            let mut item = MenuItem::new(id.to_owned(), text.to_owned());
            item.enabled = false;
            let visible = crate::context_menus::present_main_menu_file(&mut item, file, cx);
            let name = file.path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
            let text = message("messages.ActionsBundle", "action.Vcs.ShowTabbedFileHistory.for.file.text", &[&name], cx);
            let text = if item.enabled { text.replace('_', "") } else { item.text.to_string() };
            return Some(MenuPresentation { visible, ..MenuPresentation::new(&text, item.enabled) });
        }
        let Some(file) = self.file.as_ref().filter(|_| has_files) else {
            // Before the file's state is known, or without a file.
            let text = match id {
                "CheckinFiles" => "Commit\u{2026}",
                "Compare.SameVersion" => "Show Diff",
                _ => text,
            };
            let visible = match id {
                "Annotate" | "Git.RemoveFromVcs" => false,
                "Vcs.ShowHistoryForBlock" => self.window.files.in_editor,
                _ => true,
            };
            return Some(MenuPresentation { visible, ..MenuPresentation::new(text, false) });
        };
        let mut item = MenuItem { enabled: false, unported: true, ..MenuItem::new(id.to_owned(), text.to_owned()) };
        let visible = match id {
            // `SelectedBlockHistoryAction`: for an editor's lines.
            "Vcs.ShowHistoryForBlock" => self.window.files.in_editor,
            "Vcs.ShowTabbedFileHistory" => {
                item.set_enabled(file.can_show_history(&self.window.files.paths, cx));
                file.vcs.is_some()
            }
            _ => crate::context_menus::present_main_menu_file(&mut item, file, cx),
        };
        Some(MenuPresentation {
            checked: item.icon.state() == Some(true),
            visible,
            enabled: item.enabled,
            text: item.text.to_string(),
            unported: item.unported && !item.enabled,
        })
    }

    /// A group that shows as an item of its own, with or without a submenu (`Presentation.isPerformGroup`); none for another.
    /// Its item is missing where the group hides.
    pub(super) fn performing_group(&self, id: &str, text: &str, cx: &App) -> Option<Option<MenuEntry>> {
        Some(match id {
            "CopyReferencePopupGroup" => {
                let text = if text.is_empty() {
                    message("messages.ActionsBundle", "group.CopyReferencePopupGroup.text", &[], cx)
                } else {
                    text.to_owned()
                };
                let enabled = !self.window.files.paths.is_empty();
                Some(MenuEntry::Item(MenuItem { enabled, ..MenuItem::new(id.to_owned(), text) }))
            }
            crate::usage_view::history::ACTION => {
                let enabled = cx.try_global::<crate::OpenProjects>().is_some_and(|projects| !projects.0.is_empty());
                Some(MenuEntry::Item(MenuItem { enabled, ..MenuItem::new(id.to_owned(), text.to_owned()) }))
            }
            // `GitIgnoreFileActionGroup`.
            "Git.Ignore.File" => {
                let mut item = MenuItem::new(id.to_owned(), text.to_owned());
                let file = self.file.as_ref().filter(|_| !self.window.files.paths.is_empty())?;
                crate::context_menus::present_main_menu_file(&mut item, file, cx).then_some(MenuEntry::Item(item))
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_actions_follow_the_tabs_around() {
        let one = TabsState { count: 1, ..Default::default() };
        assert_eq!(one.enabled("CloseContent"), Some(true));
        assert_eq!(one.enabled("CloseAllEditorsButActive"), Some(false));
        assert_eq!(one.enabled("CloseAllToTheRight"), Some(false));
        let first = TabsState { count: 2, after: true, ..Default::default() };
        assert_eq!(first.enabled("CloseAllToTheLeft"), Some(false));
        assert_eq!(first.enabled("CloseAllToTheRight"), Some(true));
        assert_eq!(first.enabled("Unsplit"), Some(false));
        assert_eq!(first.enabled("SaveAll"), None);
        assert_eq!(TabsState::default().enabled("CloseContent"), Some(false));
    }
}
