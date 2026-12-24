// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCopyPastProvider.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DuplicateAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AbstractPermuteLinesHandler.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/CopyAsPlainTextAction.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/CopyAsRichTextAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/HideAllToolWindowsAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ShowContentAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleFullScreenAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/MaximizeToolWindowAction.java

//! The main menu's presentation of the workbench's actions (`AnAction.update` with the main
//! menu's data context): what the active project's repository allows, read when a project window
//! becomes active or its repository changes, after which the app rebuilds its menu bar.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, AppContext as _, Global};
use jolt_ui::popup_menu::{ActionTexts, MenuEntry, MenuIcon, MenuItem};

use crate::context_menus::FileContext;

/// The active project's root and what the menu's actions see there.
#[derive(Default)]
struct MainMenuContext {
    editor: Option<jolt_editor::EditMenuState>,
    root: Option<PathBuf>,
    context: Option<Rc<FileContext>>,
    places: PlacesState,
    window: WindowState,
    /// What Search Everywhere's actions see, for the window it is shown over.
    search: SearchContext,
}

/// The state that actions chosen in Search Everywhere act on: that of the window under it, which
/// isn't the active one then.
#[derive(Default)]
pub(crate) struct SearchContext {
    pub editor: Option<jolt_editor::EditMenuState>,
    /// The Project view's options and whether each is on.
    pub project_view: Vec<(&'static str, bool)>,
}

/// Whether there are places to go back and forward to in the active window, and edits.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PlacesState {
    pub back: bool,
    pub forward: bool,
    pub last_edit: bool,
    pub next_edit: bool,
}

impl PlacesState {
    fn enabled(self, id: &str) -> Option<bool> {
        Some(match id {
            "Back" => self.back,
            "Forward" => self.forward,
            "JumpToLastChange" => self.last_edit,
            "JumpToNextChange" => self.next_edit,
            _ => return None,
        })
    }
}

/// What the actions on tool windows and the frame see in the active window.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct WindowState {
    pub hide_active: bool,
    pub hide_side: bool,
    pub hide_bottom: bool,
    pub hide_all: HideAll,
    pub jump_to_last: bool,
    pub full_screen: bool,
    /// The tool window with the focus.
    pub active: Option<ActiveToolWindow>,
    /// View | Tool Windows.
    pub tool_windows: Vec<MenuEntry>,
}

/// What `HideAllToolWindowsAction` does.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum HideAll {
    #[default]
    Nothing,
    Hide,
    /// Shows those it hid.
    Restore,
}

#[derive(Clone, PartialEq)]
pub(crate) struct ActiveToolWindow {
    /// `ToolWindowManager.isMaximized`.
    pub maximized: bool,
    pub floating: bool,
    /// It is docked at the bottom, where it stretches up and down.
    pub bottom: bool,
    /// Its tabs, or its views in a drop-down list.
    pub contents: usize,
    pub views: bool,
    /// Its tabs can be closed and pinned: whether the selected one is pinned.
    pub pinned: Option<bool>,
    pub view_modes: Vec<MenuEntry>,
    pub places: Vec<MenuEntry>,
}

impl WindowState {
    fn present(&self, id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
        let active = self.active.as_ref();
        let message = |bundle: &str, key: &str| -> String {
            let text = ActionTexts::message(bundle, key, &[], cx).unwrap_or_default();
            jolt_actions::strip_mnemonic(&text)
        };
        let item = |enabled: bool| MenuPresentation { checked: false, visible: true, enabled, text: text.to_owned(), unported: false };
        let shown = |visible: bool| MenuPresentation { visible, ..item(visible) };
        Some(match id {
            "HideActiveWindow" => item(self.hide_active),
            "HideSideWindows" => item(self.hide_side),
            "HideBottomWindows" => item(self.hide_bottom),
            "HideAllWindows" => match self.hide_all {
                HideAll::Nothing => item(false),
                HideAll::Hide => MenuPresentation { text: message("messages.IdeBundle", "action.hide.all.windows"), ..item(true) },
                HideAll::Restore => MenuPresentation { text: message("messages.IdeBundle", "action.restore.windows"), ..item(true) },
            },
            "JumpToLastWindow" => item(self.jump_to_last),
            "MaximizeToolWindow" => {
                let maximized = active.is_some_and(|tool| tool.maximized);
                let key =
                    if maximized { "action.ResizeToolWindowMaximize.text.alternative" } else { "action.ResizeToolWindowMaximize.text" };
                MenuPresentation { checked: maximized, text: message("messages.ActionsBundle", key), ..item(active.is_some()) }
            }
            // They hide without a tool window to resize, not for one docked at another side.
            "ResizeToolWindowLeft" | "ResizeToolWindowRight" | "ResizeToolWindowUp" | "ResizeToolWindowDown" => {
                let docked = active.filter(|tool| !tool.floating);
                let vertical = matches!(id, "ResizeToolWindowUp" | "ResizeToolWindowDown");
                MenuPresentation { visible: docked.is_some(), ..item(docked.is_some_and(|tool| tool.bottom == vertical)) }
            }
            "CloseActiveTab" => item(active.is_some()),
            "TW.CloseAllTabs" => MenuPresentation { visible: active.is_some(), ..item(active.is_some_and(|tool| tool.pinned.is_some())) },
            "TW.CloseOtherTabs" => {
                let others = active.is_some_and(|tool| tool.pinned.is_some() && tool.contents > 1);
                MenuPresentation { visible: active.is_some(), ..item(others) }
            }
            "ShowContent" => {
                let key = if active.is_some_and(|tool| tool.views) { "action.ShowContent.views.text" } else { "action.ShowContent.text" };
                let several = active.is_some_and(|tool| tool.contents > 1);
                // Only the Project tool window's list of views is ported.
                let unported = !active.is_some_and(|tool| tool.views);
                MenuPresentation { text: message("messages.ActionsBundle", key), enabled: several && !unported, unported, ..shown(several) }
            }
            "PinToolwindowTab" => {
                let pinned = active.and_then(|tool| tool.pinned);
                let key = if pinned == Some(true) { "action.unpin.tab" } else { "action.pin.tab" };
                MenuPresentation { text: message("messages.IdeBundle", key), ..shown(pinned.is_some()) }
            }
            "DockToolWindow" => shown(active.is_some_and(|tool| tool.floating)),
            // `ide.allow.split.and.reorder.in.tool.window` is off: they aren't shown.
            "TW.SplitRight"
            | "TW.SplitAndMoveRight"
            | "TW.SplitDown"
            | "TW.SplitAndMoveDown"
            | "TW.Unsplit"
            | "TW.MoveToNextSplitter"
            | "TW.MoveToPreviousSplitter" => shown(false),
            "ToggleFullScreen" => {
                let key = if self.full_screen { "action.ToggleFullScreen.text.exit" } else { "action.ToggleFullScreen.text.enter" };
                MenuPresentation { text: message("messages.ActionsBundle", key), ..item(true) }
            }
            // Not ported, and not shown without a second display either.
            "MoveWindowBuiltinDisplayAction" if cx.displays().len() < 2 => shown(false),
            // `MacWindowActionBase` and `MacEmojiAndSymbolsInputAction`.
            "MinimizeCurrentWindow" | "ZoomCurrentWindow" | "EmojiAndSymbols" => shown(cfg!(target_os = "macos")),
            _ => return None,
        })
    }
}

impl Global for MainMenuContext {}

/// The text of a group that names itself in its code.
pub fn group_text(id: &str, cx: &App) -> String {
    let key = match id {
        "TW.MoveToGroup" => "tool.window.move.to.action.group.name",
        _ => return String::new(),
    };
    ActionTexts::message("messages.UIBundle", key, &[], cx).unwrap_or_default().to_string()
}

/// The entries of a group that computes them when it shows (`ActionGroup.getChildren`); none for one that
/// isn't known. Without entries it shows disabled.
pub fn group_entries(id: &str, cx: &App) -> Option<Vec<MenuEntry>> {
    let state = cx.try_global::<MainMenuContext>()?;
    let active = state.window.active.as_ref();
    match id {
        "ToolWindowsGroup" => Some(state.window.tool_windows.clone()),
        "TW.ViewModeGroup" => Some(active.map(|tool| tool.view_modes.clone()).unwrap_or_default()),
        "TW.MoveToGroup" => Some(active.map(|tool| tool.places.clone()).unwrap_or_default()),
        crate::workbench::WIDGETS_GROUP => Some(crate::workbench::widgets_menu(cx)),
        _ => None,
    }
}

/// How the app rebuilds its menu bar once the context changes.
pub struct RefreshMenus(pub Rc<dyn Fn(&mut App)>);

impl Global for RefreshMenus {}

/// An action as the main menu shows it.
pub struct MenuPresentation {
    pub checked: bool,
    pub visible: bool,
    pub enabled: bool,
    pub text: String,
    /// Shown but not ported (`jolt_ui::unported`).
    pub unported: bool,
}

/// The presentation of an action the workbench runs, or none for one it doesn't know.
pub fn present_main_menu(id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
    let state = cx.try_global::<MainMenuContext>()?;
    present_action(id, text, state.editor, state, cx)
}

/// The same for Search Everywhere's list of actions, in the window it is shown over.
pub fn present_in_search(id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
    let state = cx.try_global::<MainMenuContext>()?;
    if let Some((_, checked)) = state.search.project_view.iter().find(|(option, _)| *option == id) {
        return Some(MenuPresentation { checked: *checked, visible: true, enabled: true, text: text.to_owned(), unported: false });
    }
    // `ShowTrustProjectDialogAction.update`.
    if id == "ShowTrustProjectDialog" {
        let untrusted = state.root.as_deref().is_some_and(|root| !jolt_settings::trusted_projects::is_trusted(root));
        return Some(MenuPresentation { checked: false, visible: untrusted, enabled: untrusted, text: text.to_owned(), unported: false });
    }
    // `EditorToggleDecorationAction.update`.
    if id.starts_with("EditorToggleShow") {
        return Some(MenuPresentation { checked: false, visible: false, enabled: false, text: text.to_owned(), unported: false });
    }
    present_action(id, text, state.search.editor, state, cx)
}

/// The options of the classic UI and its toolbars, hidden in the New UI (`ExperimentalUI.isNewUI`,
/// `ToolbarSettings.isAvailable`).
const CLASSIC_UI: [&str; 6] = [
    "ViewMainMenu",
    "ViewNewToolbarAction",
    "ViewObsoleteToolbarAction",
    "ViewObsoleteNavBarAction",
    "ViewNavigationBar",
    "ViewMembersInNavigationBar",
];

fn present_action(
    id: &str,
    text: &str,
    editor: Option<jolt_editor::EditMenuState>,
    state: &MainMenuContext,
    cx: &App,
) -> Option<MenuPresentation> {
    if CLASSIC_UI.contains(&id) {
        return Some(MenuPresentation { checked: false, visible: false, enabled: false, text: text.to_owned(), unported: false });
    }
    if let Some(enabled) = state.places.enabled(id) {
        return Some(MenuPresentation { checked: false, visible: true, enabled, text: text.to_owned(), unported: false });
    }
    if let Some(item) = state.window.present(id, text, cx) {
        return Some(item);
    }
    if let Some(editor) = editor
        && let Some(item) = present_edit_menu(id, text, editor)
    {
        return Some(item);
    }
    let context = state.context.as_ref()?;
    let mut item = MenuItem {
        id: id.to_owned().into(),
        text: text.to_owned().into(),
        shortcut: None,
        enabled: false,
        icon: MenuIcon::None,
        submenu: None,
        unported: true,
    };
    let visible = crate::context_menus::present_main_menu(&mut item, context)?;
    Some(MenuPresentation {
        checked: item.icon == MenuIcon::Checked,
        visible,
        enabled: item.enabled,
        text: item.text.to_string(),
        unported: item.unported && !item.enabled,
    })
}

fn present_edit_menu(id: &str, text: &str, editor: jolt_editor::EditMenuState) -> Option<MenuPresentation> {
    if editor.in_search_field && !matches!(id, "Find" | "Replace" | "FindNext" | "FindPrevious" | "$Paste" | "$SelectAll") {
        return None;
    }
    let mut item = MenuPresentation { checked: false, visible: true, enabled: true, text: text.to_owned(), unported: false };
    match id {
        "MoveLineUp"
        | "MoveLineDown"
        | "MoveStatementUp"
        | "MoveStatementDown"
        | "EditorCompleteStatement"
        | "EditorJoinLines"
        | "EditorMatchBrace"
        | "EditorCodeBlockStart"
        | "EditorCodeBlockEnd"
        | "EditorCodeBlockStartWithSelection"
        | "EditorCodeBlockEndWithSelection"
        | "EditorSplitLine"
        | "EditorIndentSelection"
        | "EditorUnindentSelection"
        | "EditorIndentLineOrSelection"
        | "EditorTranspose"
        | "ConvertIndentsToSpaces"
        | "ConvertIndentsToTabs"
        | "HippieCompletion"
        | "HippieBackwardCompletion"
        | "EditorIncreaseFontSize"
        | "EditorDecreaseFontSize"
        | "EditorIncreaseFontSizeGlobal"
        | "EditorDecreaseFontSizeGlobal"
        | "EditorResetFontSize"
        | "EditorResetFontSizeGlobal" => {}
        "FillParagraph" => item.enabled = editor.can_fill,
        "MoveElementLeft" | "MoveElementRight" => item.enabled = editor.can_move_element,
        "PasteMultiple" | "GotoLine" | "GotoNextError" | "GotoPreviousError" | "ShowErrorDescription" => {}
        "GotoNextElementUnderCaretUsage" | "GotoPrevElementUnderCaretUsage" | "HighlightUsagesInFile" => {}
        "CommentByLineComment" => item.enabled = editor.comments.0,
        "CommentByBlockComment" => item.enabled = editor.comments.1,
        "MethodDown" | "MethodUp" => item.enabled = editor.structure,
        "VcsShowNextChangeMarker" | "VcsShowPrevChangeMarker" => {
            item.visible = editor.changes.is_some();
            let (next, previous) = editor.changes.unwrap_or_default();
            item.enabled = if id == "VcsShowNextChangeMarker" { next } else { previous };
        }
        "EditorToggleShowWhitespaces" => item.checked = editor.decorations.whitespaces,
        "EditorToggleShowLineNumbers" => item.checked = editor.decorations.line_numbers,
        "EditorToggleShowGutterIcons" => item.checked = editor.decorations.gutter_icons,
        "EditorToggleShowIndentLines" => item.checked = editor.decorations.indent_guides,
        "EditorAddCaretPerSelectedLine" => {}
        "EditorCloneCaretAbove"
        | "EditorCloneCaretBelow"
        | "SelectNextOccurrence"
        | "SelectAllOccurrences"
        | "UnselectPreviousOccurrence" => {}
        "EditorToggleUseSoftWraps" => item.checked = editor.soft_wraps,
        "CollapseSelection" => item.enabled = editor.can_fold,
        "CollapseBlock" => item.enabled = editor.can_fold_blocks,
        "AutoIndentLines" => item.enabled = editor.can_auto_indent,
        crate::surround_with::ACTION => item.enabled = editor.can_surround,
        crate::unwrap::ACTION => item.enabled = editor.can_unwrap,
        "InsertLiveTemplate" => item.enabled = editor.can_insert_template,
        id if jolt_editor::FOLDING_ACTIONS.contains(&id) => {}
        "EditorToggleColumnMode" => item.checked = editor.column_mode,
        "$Undo" => item.enabled = editor.undo,
        "$Redo" => item.enabled = editor.redo,
        // EditorCopyPastProvider allows cutting and copying the current line too.
        "EditorSelectWord"
        | "EditorUnSelectWord"
        | "$Copy"
        | "$Cut"
        | "$Paste"
        | "EditorPasteSimple"
        | "$Delete"
        | "$SelectAll"
        | "Find"
        | "Replace"
        | "FindNext"
        | "FindPrevious"
        | "FindWordAtCaret"
        | "FindPrevWordAtCaret"
        | "EditorToggleCase" => {}
        "CompareClipboardWithSelection" | "ReplaceInPath" | "FindInPath" | "CopyReference" | "ShowIntentionActions" | "Generate" => {}
        "GotoDeclaration" | "GotoImplementation" | "GotoTypeDeclaration" | "GotoRelated" | "FindUsages" | "ShowUsages" => {}
        crate::file_structure_popup::ACTION => item.enabled = editor.structure,
        "CallHierarchy" => item.enabled = editor.hierarchies.0,
        "TypeHierarchy" => item.enabled = editor.hierarchies.1,
        crate::documentation_popup::ACTION => item.enabled = editor.documentation,
        crate::quick_definition::ACTION | crate::quick_definition::TYPE_ACTION => {}
        "$SearchWeb" => item.enabled = editor.selection,
        "CopyAsPlainText" => item.visible = editor.selection,
        "CopyAsRichText" => item.visible = editor.selection && !editor.rich_copy,
        "EditorDuplicate" => {
            // EditorBundle action.duplicate.selection / action.duplicate.line
            item.text = if editor.selection { "Duplicate Selection" } else { "Duplicate Line" }.into();
        }
        "EditorSortLines" | "EditorReverseLines" | "EditorUniqueLines" => item.enabled = editor.multiple_lines,
        crate::refactor_this::ACTION => {}
        id if crate::refactor_this::HIDDEN.contains(&id) => item.visible = false,
        id if let Some(text) = crate::refactor_this::file_action_text(id) => item.text = text.into(),
        id => {
            item.enabled = editor.refactorings.enabled(id)?;
            item.visible = item.enabled || crate::refactor_this::is_shown_disabled(id);
            // `ExtractSuperActionBase.removeFirstWordInMainMenu`.
            if let Some(rest) = item.text.strip_prefix("Introduce ").or_else(|| item.text.strip_prefix("Extract ")) {
                item.text = rest.to_owned();
            }
        }
    }
    Some(item)
}

pub(crate) fn set_editor(editor: Option<jolt_editor::EditMenuState>, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.editor != editor {
        state.editor = editor;
        rebuild(cx);
    }
}

pub(crate) fn set_places(places: PlacesState, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.places != places {
        state.places = places;
        rebuild(cx);
    }
}

pub(crate) fn set_window(window: WindowState, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.window != window {
        state.window = window;
        rebuild(cx);
    }
}

/// Sets what Search Everywhere's actions see.
pub(crate) fn set_search_context(context: SearchContext, cx: &mut App) {
    cx.default_global::<MainMenuContext>().search = context;
}

/// Calls `changed` when what actions see may have changed.
pub(crate) fn observe<T: 'static>(cx: &mut gpui::Context<T>, changed: impl FnMut(&mut T, &mut gpui::Context<T>) + 'static) {
    cx.default_global::<MainMenuContext>();
    cx.observe_global::<MainMenuContext>(changed).detach();
}

pub(crate) fn rebuild(cx: &mut App) {
    if let Some(refresh) = cx.try_global::<RefreshMenus>().map(|refresh| refresh.0.clone()) {
        refresh(cx);
    }
}

/// Reads the project's repository state in the background, then has the menu bar rebuilt.
pub(crate) fn refresh(root: PathBuf, cx: &mut App) {
    let staging = crate::VcsSettings::get(cx).staging_area;
    let read = {
        let root = root.clone();
        cx.background_spawn(async move { FileContext::read(&root, false, staging) })
    };
    cx.spawn(async move |cx| {
        let context = read.await;
        cx.update(|cx| {
            let state = cx.default_global::<MainMenuContext>();
            state.root = Some(root);
            state.context = Some(Rc::new(context));
            rebuild(cx);
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_actions_follow_selection_and_history() {
        let mut state = jolt_editor::EditMenuState {
            changes: Some((false, true)),
            decorations: jolt_editor::Decorations { whitespaces: false, line_numbers: true, gutter_icons: true, indent_guides: true },
            soft_wraps: false,
            can_fold: false,
            column_mode: false,
            selection: false,
            rich_copy: true,
            undo: false,
            redo: true,
            multiple_lines: true,
            can_fill: false,
            can_move_element: true,
            can_auto_indent: true,
            can_surround: true,
            can_insert_template: true,
            can_unwrap: true,
            can_fold_blocks: true,
            refactorings: Default::default(),
            structure: false,
            hierarchies: (false, false),
            documentation: false,
            comments: (true, false),
            in_search_field: false,
        };
        let item = |id, state| present_edit_menu(id, "", state).unwrap();
        assert_eq!(item("EditorDuplicate", state).text, "Duplicate Line");
        let places = PlacesState { back: true, forward: false, last_edit: true, next_edit: false };
        assert_eq!(
            ["Back", "Forward", "JumpToLastChange", "JumpToNextChange", "Undo"].map(|id| places.enabled(id)),
            [Some(true), Some(false), Some(true), Some(false), None]
        );
        assert!(!item("VcsShowNextChangeMarker", state).enabled && item("VcsShowPrevChangeMarker", state).enabled);
        assert!(item("EditorToggleShowLineNumbers", state).checked && !item("EditorToggleShowWhitespaces", state).checked);
        assert!(!item("CollapseSelection", state).enabled);
        state.soft_wraps = true;
        assert!(item("EditorToggleUseSoftWraps", state).checked);
        assert!(item("$Cut", state).enabled);
        assert!(!item("$Undo", state).enabled);
        assert!(item("$Redo", state).enabled);
        assert!(!item("CopyAsPlainText", state).visible);
        assert!(item("EditorSortLines", state).enabled);
        state.selection = true;
        state.multiple_lines = false;
        assert_eq!(item("EditorDuplicate", state).text, "Duplicate Selection");
        assert!(item("CopyAsPlainText", state).visible);
        assert!(!item("CopyAsRichText", state).visible);
        state.rich_copy = false;
        assert!(item("CopyAsRichText", state).visible);
        assert!(!item("EditorReverseLines", state).enabled);
        state.in_search_field = true;
        assert!(item("FindNext", state).enabled);
        assert!(present_edit_menu("EditorDuplicate", "", state).is_none());
    }
}
