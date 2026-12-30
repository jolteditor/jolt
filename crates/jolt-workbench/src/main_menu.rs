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
// - platform/platform-impl/src/com/intellij/ide/actions/TogglePresentationModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleDistractionFreeModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleZenModeAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ShowLogAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CloseProjectsActionBase.kt
// - platform/platform-impl/src/com/intellij/ide/RecentProjectListActionProvider.kt
// - platform/lang-impl/src/com/intellij/ide/actions/GotoClassAction.java
// - platform/lang-impl/src/com/intellij/openapi/wm/impl/ProjectWindowActionGroup.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ShowLineBookmarksAction.kt
// - platform/smRunner/src/com/intellij/execution/testframework/sm/runner/history/actions/ImportTestsFromFileAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsGroupsActionGroup.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsMainMenuActionGroup.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/VcsShowLogAction.kt
// - plugins/git4idea/backend/src/actions/GitMainMenuActionGroup.kt
// - plugins/git4idea/backend/src/actions/GitRepositoryStateActionGroup.kt

//! The main menu's presentation of the workbench's actions (`AnAction.update` with the main
//! menu's data context): what the active project's repository allows, read when a project window
//! becomes active or its repository changes, after which the app rebuilds its menu bar.

mod files;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext as _, Global, SharedString};
use jolt_ui::menu_bar::BarMenu;
use jolt_ui::mnemonic::Mnemonic;
use jolt_ui::popup_menu::{ActionTexts, MenuEntry, MenuIcon, MenuItem};

use crate::context_menus::FileContext;
use crate::editor_area::breadcrumbs;
use crate::project_sidebar::SidebarState;
use crate::tab_navigation::TabStep;
pub(crate) use files::{FileState, NEEDS_EDITOR, TabsState, separator_of};

/// A message without its mnemonic.
pub(crate) fn message(bundle: &str, key: &str, args: &[&str], cx: &App) -> String {
    // What the arguments bring may have ampersands of its own.
    const AMPERSAND: &str = "\u{E000}";
    let args: Vec<String> = args.iter().map(|arg| arg.replace('&', AMPERSAND)).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // A sign that the text itself has is escaped in it (`BundleBase.replaceMnemonicAmpersand`).
    let text = ActionTexts::message(bundle, key, &args, cx).unwrap_or_default().replace("\\&", AMPERSAND);
    jolt_actions::strip_mnemonic(&text).replace(AMPERSAND, "&")
}

/// A tooltip or another plain text of the Git plugin's.
pub(crate) fn git_message(key: &str, cx: &App) -> String {
    message("messages.GitBundle", key, &[], cx)
}

/// A text of the log, as it is: what `args` bring may have ampersands of its own.
pub(crate) fn log_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.VcsLogBundle", key, args, cx).unwrap_or_default()
}

/// The text of a control, with its mnemonic marked (`jolt_ui::mnemonic::MNEMONIC`).
pub(crate) fn control_text(bundle: &str, key: &str, args: &[&str], cx: &App) -> SharedString {
    jolt_ui::mnemonic::replace_mnemonic_ampersand(&ActionTexts::message(bundle, key, args, cx).unwrap_or_default()).into()
}

/// The active project's root and what the menu's actions see there.
#[derive(Default)]
struct MainMenuContext {
    editor: Option<jolt_editor::EditMenuState>,
    /// The project whose state was asked for last. What another one's still gives is left out.
    asked: Option<PathBuf>,
    root: Option<PathBuf>,
    context: Option<Rc<FileContext>>,
    /// The state of the first of the current files, once it is read.
    file: Option<Rc<FileContext>>,
    /// The other projects opened before: the text of each and where it is.
    recent_projects: Vec<(String, PathBuf)>,
    places: PlacesState,
    undo: [Option<String>; 2],
    window: WindowState,
    /// What Search Everywhere's actions see, for the window it is shown over.
    search: SearchContext,
    /// Whether the menu bar is about to be rebuilt.
    is_outdated: bool,
}

/// The state that actions chosen in Search Everywhere act on: that of the window under it, which
/// isn't the active one then.
#[derive(Default)]
pub(crate) struct SearchContext {
    pub editor: Option<jolt_editor::EditMenuState>,
    /// The Project view's options and whether each is on.
    pub project_view: Vec<(&'static str, bool)>,
    /// The editor's language if it can have sticky lines, by its name for people.
    pub sticky_language: Option<&'static str>,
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
    /// Whether a tool window with occurrences to go to is open (`OccurenceNavigator`).
    pub occurrences: bool,
    pub files: FileState,
    pub tabs: TabsState,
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
    /// Whether the selected tab is pinned, if it can be.
    pub pinned: Option<bool>,
    /// Some of its tabs can be closed, and some besides the selected one.
    pub has_closeable: bool,
    pub has_closeable_others: bool,
    pub view_modes: Vec<MenuEntry>,
    pub places: Vec<MenuEntry>,
}

impl WindowState {
    fn present(&self, id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
        let active = self.active.as_ref();
        let message = |bundle: &str, key: &str| message(bundle, key, &[], cx);
        let item = |enabled: bool| MenuPresentation::new(text, enabled);
        let shown = |visible: bool| MenuPresentation { visible, ..item(visible) };
        Some(match id {
            // `ShowPopupMenuAction.update`: with a component that has the focus.
            jolt_ui::SHOW_CONTEXT_MENU => item(true),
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
            "TW.CloseAllTabs" => MenuPresentation { visible: active.is_some(), ..item(active.is_some_and(|tool| tool.has_closeable)) },
            "TW.CloseOtherTabs" => {
                let others = active.is_some_and(|tool| tool.has_closeable_others);
                MenuPresentation { visible: active.is_some(), ..item(others) }
            }
            "ShowContent" => {
                let key = if active.is_some_and(|tool| tool.views) { "action.ShowContent.views.text" } else { "action.ShowContent.text" };
                let several = active.is_some_and(|tool| tool.contents > 1);
                MenuPresentation { text: message("messages.ActionsBundle", key), ..shown(several) }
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
            "ToggleFullScreen" | "ToggleDistractionFreeMode" | "TogglePresentationMode" | "ToggleZenMode" => {
                let key = crate::workbench::mode_text(id, self.full_screen, cx).unwrap_or_default();
                MenuPresentation { text: message("messages.ActionsBundle", &key), ..item(true) }
            }
            // Not ported, and not shown without a second display either.
            "MoveWindowBuiltinDisplayAction" if cx.displays().len() < 2 => shown(false),
            // `MacWindowActionBase` and `MacEmojiAndSymbolsInputAction`.
            "MinimizeCurrentWindow" | "ZoomCurrentWindow" | "EmojiAndSymbols" => shown(cfg!(target_os = "macos")),
            // `TabNavigationActionBase.update`, of a tool window's tabs.
            _ if TabStep::of(id).is_some() && active.is_some() => item(active.is_some_and(|tool| tool.contents > 1)),
            // `OccurenceNavigatorActionBase.update`.
            "NextOccurence" | "PreviousOccurence" => shown(self.occurrences),
            _ => return self.files.present(id, text, cx).or_else(|| self.tabs.present(id, text, cx)),
        })
    }
}

/// Actions that show only where they apply (`Presentation.setEnabledAndVisible` in their `update`, or a compact menu's when
/// they are disabled), which is nowhere in Jolt.
const NEVER_APPLY: &[&str] = &[
    // While IntelliJ is to ask where a project opens, or can't attach one.
    "AttachProject",
    // For template languages.
    "ChangeTemplateDataLanguage",
    // For their shortcuts only.
    "CopyPaths",
    // In a comparison's search.
    "Vcs.Diff.ToggleSearchInChanges",
    // Where there are pages or sources to show.
    "ExternalJavaDoc",
    "ViewSource",
    // The old Recent Files, and the options of an open one.
    "RecentFilesFallback",
    "RecentChangedFilesFallback",
    "SwitcherIterateItems",
    "SwitcherIterateItemsFallback",
    "SwitcherRecentEditedChangedToggleCheckBox",
    "SwitcherRecentEditedChangedToggleCheckBoxFallback",
    // While something runs or is debugged.
    "UpdateRunningApplication",
    "Pause",
    "Debugger.RestoreBreakpoint",
    // Linux with `xdg-desktop-menu`.
    "CreateDesktopEntry",
    // Shallow clones, which Jolt doesn't look for.
    "Git.Unshallow",
    "Git.RevertResolved",
    // In a comparison, or the welcome screen's files.
    "WelcomeSaveFileAction",
    "WelcomeFileChangeLanguage",
    "StartNewUsersOnboarding",
    // The pages and services of a product (`ExternalProductResourceUrls`), which Jolt has none of.
    "TechnicalSupport",
    "WhatsNewAction",
    "OnlineDocAction",
    "Help.JetBrainsTV",
    "Help.KeymapReference",
    "ReportProblem",
    "SendFeedback",
    // Windows.
    "ResetWindowsDefenderNotification",
];

/// Actions that hide without an editor.
const EDITOR_ONLY: [&str; 2] = ["EditorToggleColumnMode", "GotoLine"];

/// Actions that name themselves in their code when they show: the bundle and key of the text.
const NAMED: [(&str, &str, &str); 6] = [
    ("TogglePresentationMode", "messages.ActionsBundle", "action.TogglePresentationMode.enter"),
    ("ToggleDistractionFreeMode", "messages.ActionsBundle", "action.ToggleDistractionFreeMode.enter"),
    ("ToggleZenMode", "messages.ActionsBundle", "action.ToggleZenMode.enter"),
    ("ShowBookmarks", "messages.BookmarkBundle", "show.line.bookmarks.action.text"),
    ("ToggleFindInSelection", "messages.FindBundle", "find.selection.only"),
    ("ImportTestsFromFile", "messages.SmRunnerBundle", "sm.test.runner.import.test"),
];

/// A text and the mnemonic in it (`TextWithMnemonic`).
pub struct MarkedText {
    pub text: String,
    pub mnemonic: Option<Mnemonic>,
}

impl MarkedText {
    /// A text with the mnemonic's marker still in it.
    fn new(text: &str) -> Self {
        let (text, index) = jolt_actions::split_mnemonic(text);
        Self { mnemonic: index.map(|index| Mnemonic::new(text.clone(), index)), text }
    }

    fn message(bundle: &str, key: &str, args: &[&str], cx: &App) -> Self {
        Self::new(&ActionTexts::message(bundle, key, args, cx).unwrap_or_default())
    }
}

/// The text of an action that names itself in its code.
pub fn own_text(id: &str, cx: &App) -> Option<MarkedText> {
    let marked = |bundle: &str, key: &str, args: &[&str]| Some(MarkedText::message(bundle, key, args, cx));
    if let Some((_, bundle, key)) = NAMED.iter().find(|(named, ..)| *named == id) {
        return marked(bundle, key, &[]);
    }
    let text = match id {
        // `CommonBundle.settingsAction`, `action.settings`; the application's menu has it on macOS.
        "ShowSettings" => "Se_ttings…".to_owned(),
        // `addTextOverride(ActionPlaces.MAIN_MENU)`: `GotoClassPresentationUpdater.getActionTitle`.
        "GotoClass" => {
            let kind = message("messages.IdeBundle", "go.to.class.kind.text", &[], cx);
            let mut letters = kind.chars();
            let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
            format!("{first}{}...", letters.as_str())
        }
        // `SwitchIdeScaleAction.update`.
        "SwitchIdeScaleAction" => {
            let scale = jolt_ui::ide_scale::IdeScale::get(cx).current().to_string();
            return marked("messages.UIBundle", "switch.ide.scale.action.format", &[&scale]);
        }
        "Vcs.Show.Log" => return marked("messages.VcsLogBundle", "action.Vcs.Show.Log.text.template", &["Git"]),
        // `OpenAnotherLogTabAction.update`.
        "Vcs.Log.OpenAnotherTab" => return marked("messages.VcsLogBundle", "vcs.log.action.open.new.tab.with.log", &["Git"]),
        "Vcs.Log.OpenAnotherTabInEditor" => {
            return marked("messages.VcsLogBundle", "vcs.log.action.open.new.tab.with.log.in.editor", &["Git"]);
        }
        // `MaximizeEditorInSplitAction`'s constructor.
        "MaximizeEditorInSplit" => {
            let text = |key: &str| message("messages.IdeBundle", key, &[], cx);
            format!("{}/{}", text("action.maximize.editor"), text("action.normalize.splits"))
        }
        "ShowLog" => {
            let manager = jolt_settings::file_manager_name();
            return marked("messages.ActionsBundle", "show.log.in.action.text", &[manager]);
        }
        _ => return None,
    };
    Some(MarkedText::new(&text))
}

impl Global for MainMenuContext {}

/// The text of a group that names itself in its code.
pub fn group_text(id: &str, cx: &App) -> String {
    match id {
        "TW.MoveToGroup" => message("messages.UIBundle", "tool.window.move.to.action.group.name", &[], cx),
        "Git.MainMenu.FileActions" => {
            cx.try_global::<MainMenuContext>().map(|state| state.window.files.git_group_text(cx)).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// Whether a group shows (`ActionGroup.update`).
pub fn shows_group(id: &str, cx: &App) -> bool {
    let vcs = cx.try_global::<MainMenuContext>().and_then(|state| state.context.as_ref()).and_then(|context| context.vcs.as_ref());
    match id {
        // `VcsGroupsActionGroup.update`: in a trusted project.
        "VcsGroups" => cx
            .try_global::<MainMenuContext>()
            .and_then(|state| state.root.as_ref())
            .is_some_and(|root| jolt_settings::trusted_projects::is_trusted(root)),
        // Git has a menu of its own (`VcsPresentation.isWithCustomMenu`).
        "Vcs.MainMenu" => vcs.is_none(),
        "Git.MainMenu" => vcs.is_some(),
        "Git.MainMenu.MergeActions" => vcs.is_some_and(|vcs| vcs.state == jolt_git::RepositoryState::Merging),
        "Git.MainMenu.RebaseActions" => vcs.is_some_and(|vcs| vcs.state == jolt_git::RepositoryState::Rebasing),
        _ => true,
    }
}

/// `VcsGroupsActionGroup.update`: the version control's name, or what they are called without one.
pub fn vcs_menu_text(cx: &App) -> MarkedText {
    if shows_group("Git.MainMenu", cx) {
        return MarkedText::message("messages.GitBundle", "git4idea.vcs.name.with.mnemonic", &[], cx);
    }
    MarkedText::message("messages.VcsBundle", "vcs.generic.name.with.mnemonic", &[], cx)
}

/// The item of a group that shows as one; none for another. It is missing where the group hides.
pub fn performing_group(id: &str, text: &str, cx: &App) -> Option<Option<MenuEntry>> {
    cx.try_global::<MainMenuContext>()?.performing_group(id, text, cx)
}

/// `ProjectWindowActionGroup`: the open projects by name, the active window's checked, those of one name by their folders.
pub fn project_windows(cx: &App) -> Vec<MenuEntry> {
    let root = cx.try_global::<MainMenuContext>().and_then(|state| state.root.clone());
    let mut projects: Vec<_> = cx.try_global::<crate::OpenProjects>().map(|open| open.0.iter().collect()).unwrap_or_default();
    projects.sort_by_key(|project| project.name.to_lowercase());
    let several = |name: &str| projects.iter().filter(|project| project.name.as_ref() == name).count() > 1;
    projects
        .iter()
        .map(|project| {
            let folder = || crate::project_widget::path_to_display(&project.root);
            let text = if several(&project.name) { folder() } else { project.name.to_string() };
            let icon = if root.as_ref() == Some(&project.root) { MenuIcon::Checked } else { MenuIcon::None };
            MenuEntry::Item(MenuItem { icon, ..MenuItem::new(format!("{PROJECT_ACTION}{}", project.root.display()), text) })
        })
        .collect()
}

/// The id of the action that opens a project or brings its window to the front, before the project's folder
/// (`ReopenProjectAction`, `ProjectWindowAction`).
pub const PROJECT_ACTION: &str = "project:";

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
        crate::workbench::MENU_MODES => crate::workbench::menu_modes(cx),
        "NewElementInMenuGroup" => Some(crate::context_menus::new_menu(state.root.as_deref(), cx)),
        // `RecentProjectsGroup`, without the project of the window.
        "$LRU" => {
            let project = |(text, path): &(String, PathBuf)| {
                MenuEntry::Item(MenuItem::new(format!("{PROJECT_ACTION}{}", path.display()), text.clone()))
            };
            let mut entries: Vec<_> = state.recent_projects.iter().map(project).collect();
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            let manage = ActionTexts::text("ManageRecentProjects", None, cx).unwrap_or_default();
            entries.push(MenuEntry::Item(MenuItem { enabled: false, unported: true, ..MenuItem::new("ManageRecentProjects", manage) }));
            Some(entries)
        }
        _ => None,
    }
}

/// The entries of a group that computes them and shows them in place, without a submenu of its own.
pub fn inline_entries(id: &str, cx: &App) -> Option<Vec<MenuEntry>> {
    (id == "CustomLayoutsGroup").then(|| crate::workbench::layouts_menu(cx))
}

/// The action of the menu button in a window's header (`MainMenuButton`).
pub const SHOW_MENU: &str = "MainMenuButton.ShowMenu";

/// The main menu's menus and what they show now, for the windows that show it themselves (`IdeJMenuBar`).
pub struct MainMenus(pub Rc<dyn Fn(&App) -> Vec<BarMenu>>);

impl Global for MainMenus {}

impl MainMenus {
    pub(crate) fn current(cx: &App) -> Vec<BarMenu> {
        let Some(menus) = cx.try_global::<Self>().map(|menus| menus.0.clone()) else { return Vec::new() };
        menus(cx)
    }
}

/// The main menu's names, without entries, for the windows that show them all the time. They are there where windows have the main
/// menu themselves.
#[derive(Clone, Default)]
pub struct MenuNames(Rc<Vec<BarMenu>>);

impl Global for MenuNames {}

impl MenuNames {
    pub(crate) fn current(cx: &App) -> Rc<Vec<BarMenu>> {
        cx.try_global::<Self>().map(|names| names.0.clone()).unwrap_or_default()
    }

    /// Has the windows show these names.
    pub fn set(names: Vec<BarMenu>, cx: &mut App) {
        if *Self::current(cx) != names {
            cx.set_global(Self(Rc::new(names)));
            cx.refresh_windows();
        }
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

impl MenuPresentation {
    fn new(text: impl Into<String>, enabled: bool) -> Self {
        Self { checked: false, visible: true, enabled, text: text.into(), unported: false }
    }

    fn hidden() -> Self {
        Self { visible: false, ..Self::new("", false) }
    }
}

/// Whoever knows all actions shows the entries of a menu as the main menu does.
pub struct PresentMenu(pub Rc<PresentEntries>);

type PresentEntries = dyn Fn(&[jolt_actions::MenuEntry], &App) -> Vec<MenuEntry>;

impl gpui::Global for PresentMenu {}

impl PresentMenu {
    pub(crate) fn entries(menu: &[jolt_actions::MenuEntry], cx: &App) -> Vec<MenuEntry> {
        cx.try_global::<Self>().map(|present| (present.0)(menu, cx)).unwrap_or_default()
    }
}

/// The presentation of an action the workbench runs, or none for one it doesn't know.
pub fn present_main_menu(id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
    let state = cx.try_global::<MainMenuContext>()?;
    if NEVER_APPLY.contains(&id) {
        return Some(MenuPresentation::hidden());
    }
    let own = own_text(id, cx);
    present_action(id, own.as_ref().map_or(text, |own| &own.text), state.editor, state, cx)
}

/// The same for Search Everywhere's list of actions, in the window it is shown over.
pub fn present_in_search(id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
    let state = cx.try_global::<MainMenuContext>()?;
    if let Some((_, checked)) = state.search.project_view.iter().find(|(option, _)| *option == id) {
        return Some(MenuPresentation { checked: *checked, visible: true, enabled: true, text: text.to_owned(), unported: false });
    }
    // `StickyLinesDisableAction.update`, `StickyLinesDisableForLangAction.update`.
    let has_sticky_lines = jolt_editor::EditorSettings::get(cx).sticky_lines;
    match (id, state.search.sticky_language) {
        ("EditorStickyConfigure", _) => return Some(MenuPresentation::new(text, true)),
        ("EditorStickyLinesDisable", _) if has_sticky_lines => return Some(MenuPresentation::new(text, true)),
        ("EditorStickyLinesDisableForLang", Some(language)) if has_sticky_lines => {
            let key = "action.EditorStickyLinesDisableForLang.for.lang.text";
            let text = ActionTexts::message("messages.ActionsBundle", key, &[language], cx);
            return Some(MenuPresentation::new(text.unwrap_or_default(), true));
        }
        ("EditorStickyLinesDisable" | "EditorStickyLinesDisableForLang", _) => return Some(MenuPresentation::hidden()),
        _ => {}
    }
    // `ToggleBreadcrumbsSettingsAction`: what isn't a file's editor shows them by the settings alone.
    let editor = state.search.editor.map(|editor| editor.breadcrumbs);
    let shown = editor.unwrap_or_else(|| Some(jolt_editor::EditorSettings::get(cx).breadcrumbs));
    if let Some(checked) = breadcrumbs::is_chosen(id, shown.unwrap_or_default(), cx) {
        let item = MenuPresentation { checked, ..MenuPresentation::new(text, true) };
        return Some(if shown.is_some() { item } else { MenuPresentation::hidden() });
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
    present_elsewhere(id, text, state.search.editor, state, cx)
}

/// How an action is presented where the focus is: in toolbars, and performed by its shortcut.
pub fn present_at_focus(id: &str, text: &str, cx: &App) -> Option<MenuPresentation> {
    let state = cx.try_global::<MainMenuContext>()?;
    present_elsewhere(id, text, state.editor, state, cx)
}

/// How an action is presented outside of the main menu.
fn present_elsewhere(
    id: &str,
    text: &str,
    editor: Option<jolt_editor::EditMenuState>,
    state: &MainMenuContext,
    cx: &App,
) -> Option<MenuPresentation> {
    // These hide only in the main menu (`RestoreDefaultLayoutAction`, `StoreDefaultLayoutAction`).
    if matches!(id, "RestoreDefaultLayout" | "StoreDefaultLayout") {
        return Some(MenuPresentation::new(text, id == "RestoreDefaultLayout" || !crate::workbench::is_factory_default_active(cx)));
    }
    present_action(id, text, editor, state, cx)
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
    // `UndoManagerImpl.getUndoOrRedoActionNameAndDescription`.
    let undone = match id {
        "$Undo" => state.undo[0].as_ref().zip(Some("undo.command")),
        "$Redo" => state.undo[1].as_ref().zip(Some("redo.command")),
        _ => None,
    };
    if let Some((name, key)) = undone {
        let shown = if name.chars().count() > 30 { name.chars().take(30).chain("...".chars()).collect() } else { name.clone() };
        let text = message("messages.IdeBundle", key, &[&shown], cx);
        return Some(MenuPresentation { checked: false, visible: true, enabled: true, text, unported: false });
    }
    if let Some(item) = state.window.present(id, text, cx).or_else(|| state.present_git_file_action(id, text, cx)) {
        return Some(item);
    }
    // `CloseAllUnmodifiedEditorsAction.isActionEnabled`: with version control only.
    if id == "CloseAllUnmodifiedEditors" && !shows_group("Git.MainMenu", cx) {
        return Some(MenuPresentation::new(text, false));
    }
    let projects = cx.try_global::<crate::OpenProjects>().map_or(0, |projects| projects.0.len());
    match id {
        "CloseProject" => return Some(MenuPresentation::new(text, projects > 0)),
        "EditorCenterView" => {
            let checked = jolt_editor::ViewMode::get(cx).distraction_free;
            return Some(MenuPresentation { checked, ..MenuPresentation::new(text, projects > 0) });
        }
        "EnableCommandCompletion" => {
            let checked = jolt_editor::CompletionSettings::get(cx).commands;
            return Some(MenuPresentation { checked, ..MenuPresentation::new(text, true) });
        }
        "ToggleCompactMode" => {
            return Some(MenuPresentation { checked: crate::workbench::is_compact(cx), ..MenuPresentation::new(text, true) });
        }
        crate::presentation_assistant::TOGGLE => {
            let checked = crate::presentation_assistant::is_on(cx);
            return Some(MenuPresentation { checked, ..MenuPresentation::new(text, true) });
        }
        _ if let Some(enabled) = crate::workbench::is_quick_switch_enabled(id, cx) => {
            return Some(MenuPresentation::new(text, enabled && projects > 0));
        }
        // In the main menu these two are in the active layout's submenu.
        "RestoreDefaultLayout" | "StoreDefaultLayout" => return Some(MenuPresentation::hidden()),
        "RestoreFactoryDefaultLayout" => {
            let checked = crate::workbench::is_factory_default_active(cx);
            return Some(MenuPresentation { checked, ..MenuPresentation::new(text, projects > 0) });
        }
        "StoreNewLayout" => return Some(MenuPresentation::new(text, projects > 0)),
        "CloseAllProjects" | "CloseOtherProjects" => {
            return Some(MenuPresentation { visible: projects > 1, ..MenuPresentation::new(text, projects > 1) });
        }
        // `GotoCustomRegionAction.update`.
        "GotoCustomRegion" if editor.is_none() => return Some(MenuPresentation::hidden()),
        // From this computer's home, to any.
        "NextProjectWindow" | "PreviousProjectWindow" => {
            return Some(MenuPresentation::new(text, projects > usize::from(state.root.is_some())));
        }
        // `StartUseVcsAction` and `GitInit`: without a repository.
        "Start.Use.Vcs" | "Git.Init" if state.context.as_ref().is_some_and(|context| context.vcs.is_some()) => {
            return Some(MenuPresentation::hidden());
        }
        _ => {}
    }
    if let Some(item) = editor.and_then(|editor| present_edit_menu(id, text, editor)) {
        return Some(item);
    }
    // Without an editor its actions are disabled, and some hide.
    if editor.is_none()
        && let Some(item) = present_edit_menu(id, text, jolt_editor::EditMenuState::default())
    {
        let visible = item.visible && !EDITOR_ONLY.contains(&id);
        // `DuplicateAction.update`.
        let text = if id == "EditorDuplicate" { text.to_owned() } else { item.text };
        return Some(MenuPresentation { visible, checked: false, enabled: false, text, unported: false });
    }
    let context = state.context.as_ref()?;
    let mut item = MenuItem { enabled: false, unported: true, ..MenuItem::new(id.to_owned(), text.to_owned()) };
    let visible = crate::context_menus::present_main_menu(&mut item, context)?;
    Some(MenuPresentation {
        checked: item.icon.state() == Some(true),
        visible,
        enabled: item.enabled,
        text: item.text.to_string(),
        unported: item.unported && !item.enabled,
    })
}

/// What works in the editor of a file only, and not yet in a comparison's sides.
const NOT_IN_COMPARISONS: [&str; 17] = [
    "CompareClipboardWithSelection",
    "CopyReference",
    "ShowIntentionActions",
    "Generate",
    "GotoDeclaration",
    "GotoImplementation",
    "GotoTypeDeclaration",
    "GotoRelated",
    "FindUsages",
    "ShowUsages",
    "ShowSettingsAndFindUsages",
    "InsertLiveTemplate",
    crate::file_structure_popup::ACTION,
    crate::quick_definition::ACTION,
    crate::quick_definition::TYPE_ACTION,
    crate::workbench::SAVE_AS_TEMPLATE,
    crate::refactor_this::ACTION,
];

fn present_edit_menu(id: &str, text: &str, editor: jolt_editor::EditMenuState) -> Option<MenuPresentation> {
    if editor.in_search_field && !matches!(id, "Find" | "Replace" | "FindNext" | "FindPrevious" | "$Paste" | "$SelectAll") {
        return None;
    }
    let mut item = MenuPresentation { checked: false, visible: true, enabled: true, text: text.to_owned(), unported: false };
    match id {
        id if editor.in_comparison && NOT_IN_COMPARISONS.contains(&id) => item.enabled = false,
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
        | "EditorUnindentSelection"
        | "EditorIndentLineOrSelection"
        | "EditorTranspose"
        | "ConvertIndentsToSpaces"
        | "ConvertIndentsToTabs"
        | "HippieCompletion"
        | "HippieBackwardCompletion"
        | "CodeCompletion"
        | "SmartTypeCompletion"
        | "EditorIncreaseFontSize"
        | "EditorDecreaseFontSize"
        | "EditorIncreaseFontSizeGlobal"
        | "EditorDecreaseFontSizeGlobal"
        | "EditorResetFontSize"
        | "EditorResetFontSizeGlobal" => {}
        "ParameterInfo" => item.enabled = editor.parameters,
        // `IndentSelectionAction.Handler.isEnabledForCaret`.
        "EditorIndentSelection" => item.enabled = editor.selection,
        "FillParagraph" => item.enabled = editor.can_fill,
        "MoveElementLeft" | "MoveElementRight" => item.enabled = editor.can_move_element,
        "PasteMultiple" | "GotoLine" | "GotoCustomRegion" | "GotoNextError" | "GotoPreviousError" => {}
        "ShowErrorDescription" => item.enabled = editor.problem,
        "GotoNextElementUnderCaretUsage" | "GotoPrevElementUnderCaretUsage" | "HighlightUsagesInFile" | "FindUsagesInFile" => {}
        "CommentByLineComment" => item.enabled = editor.comments.0,
        "CommentByBlockComment" => item.enabled = editor.comments.1,
        "MethodDown" | "MethodUp" => item.enabled = editor.structure,
        "VcsShowNextChangeMarker" | "VcsShowPrevChangeMarker" => {
            item.visible = editor.changes.is_some();
            let (next, previous) = editor.changes.unwrap_or_default();
            item.enabled = if id == "VcsShowNextChangeMarker" { next } else { previous };
        }
        "Vcs.RollbackChangedLines" | "Vcs.ShowDiffChangedLines" => {
            item.visible = editor.changes.is_some();
            item.enabled = editor.change_selected;
        }
        "EditorToggleShowWhitespaces" => item.checked = editor.decorations.whitespaces,
        "EditorToggleShowLineNumbers" => item.checked = editor.decorations.line_numbers,
        "EditorToggleShowGutterIcons" => item.checked = editor.decorations.gutter_icons,
        "EditorToggleShowIndentLines" => item.checked = editor.decorations.indent_guides,
        breadcrumbs::TOGGLE => {
            item.checked = editor.breadcrumbs == Some(true);
            item.visible = editor.breadcrumbs.is_some();
            item.enabled = item.visible;
        }
        "EditorAddCaretPerSelectedLine" => {}
        "EditorCloneCaretAbove"
        | "EditorCloneCaretBelow"
        | "SelectNextOccurrence"
        | "SelectAllOccurrences"
        | "UnselectPreviousOccurrence" => {}
        "EditorToggleUseSoftWraps" => item.checked = editor.soft_wraps,
        "CollapseSelection" => item.enabled = editor.can_fold,
        "CollapseBlock" => item.enabled = editor.can_fold_blocks,
        // `ShowContainerInfoAction.isValidForFile`: only plain text has no structure view.
        "EditorContextInfo" => item.enabled = !editor.can_fill,
        "AutoIndentLines" => item.enabled = editor.can_auto_indent,
        crate::surround_with::ACTION => item.enabled = editor.can_surround,
        crate::unwrap::ACTION => item.enabled = editor.can_unwrap,
        "InsertLiveTemplate" => item.enabled = editor.can_insert_template,
        id if let Some(at) = jolt_editor::MARKDOWN_ACTIONS.iter().position(|action| *action == id) => {
            (item.enabled, item.checked) = editor.markdown.map_or((false, false), |states| states[at]);
        }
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
        "EditorPasteFromX11" => item.enabled = jolt_ui::clipboard::system_selection::EXISTS,
        "CompareClipboardWithSelection" | "ReplaceInPath" | "FindInPath" | "CopyReference" | "ShowIntentionActions" | "Generate" => {}
        "GotoDeclaration" | "GotoImplementation" | "GotoTypeDeclaration" | "GotoRelated" | "FindUsages" | "ShowUsages" => {}
        "ShowSettingsAndFindUsages" | crate::file_structure_popup::ACTION => {}
        "CallHierarchy" => item.enabled = editor.hierarchies.0,
        "TypeHierarchy" => item.enabled = editor.hierarchies.1,
        crate::documentation_popup::ACTION => item.enabled = editor.documentation,
        crate::quick_definition::ACTION | crate::quick_definition::TYPE_ACTION => {}
        "$SearchWeb" | crate::workbench::SAVE_AS_TEMPLATE => item.enabled = editor.selection,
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
            item.text = jolt_editor::refactoring_in_menu(&item.text).to_owned();
        }
    }
    Some(item)
}

pub(crate) fn set_editor(editor: Option<jolt_editor::EditMenuState>, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.editor != editor {
        state.editor = editor;
        rebuild_soon(cx);
    }
}

/// The names of the changes to files that Undo and Redo come to next.
pub(crate) fn set_undo(names: [Option<String>; 2], cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.undo != names {
        state.undo = names;
        rebuild_soon(cx);
    }
}

pub(crate) fn set_places(places: PlacesState, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.places != places {
        state.places = places;
        rebuild_soon(cx);
    }
}

pub(crate) fn set_window(window: WindowState, cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    if state.window != window {
        let (was, is) = (&state.window.files, &window.files);
        let other_file = was.subject() != is.subject() || was.annotated != is.annotated;
        state.window = window;
        if other_file {
            state.file = None;
            read_file(cx);
        }
        rebuild_soon(cx);
    }
}

/// The current files as they were last presented, unless they changed since (`forget_files`).
pub(crate) fn last_files(cx: &App) -> Option<&FileState> {
    cx.try_global::<MainMenuContext>().map(|state| &state.window.files)
}

/// Has the current files looked at again: whether they can be written has changed.
pub(crate) fn forget_files(cx: &mut App) {
    cx.default_global::<MainMenuContext>().window.files = FileState::default();
}

/// Reads the state of the first of the current files in its repository, in the background.
fn read_file(cx: &mut App) {
    let staging = crate::VcsSettings::get(cx).staging_area;
    let state = cx.default_global::<MainMenuContext>();
    let Some(path) = state.window.files.subject().cloned() else { return };
    // Its repository is read first.
    let Some(known) = state.context.as_ref().and_then(|context| context.known()) else { return };
    let annotated = state.window.files.annotated;
    let read = {
        let path = path.clone();
        cx.background_spawn(async move { FileContext::read_in(&path, annotated, staging, Some(&known)) })
    };
    cx.spawn(async move |cx| {
        let file = read.await;
        cx.update(|cx| {
            let state = cx.default_global::<MainMenuContext>();
            if state.window.files.subject() == Some(&path) {
                state.file = Some(Rc::new(file));
                rebuild(cx);
            }
        });
    })
    .detach();
}

/// Reads the names of the other recent projects, with their branches, in the background
/// (`RecentProjectListActionProvider.getActionsWithoutGroups`).
pub(crate) fn refresh_recent_projects(cx: &mut App) {
    let root = cx.default_global::<MainMenuContext>().root.clone();
    let read = cx.background_spawn(async move {
        let paths: Vec<PathBuf> = jolt_settings::recent_projects::recent_projects().into_iter().map(|project| project.path).collect();
        let name = |path: &PathBuf| path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let is_distinct = |project: &PathBuf| paths.iter().filter(|path| name(path) == name(project)).count() == 1;
        let others = paths.iter().filter(|path| Some(*path) != root.as_ref());
        others
            .map(|path| {
                let branch = jolt_git::Repository::locate(path).and_then(|repository| repository.current_branch());
                let shown = if is_distinct(path) { name(path) } else { crate::project_widget::path_to_display(path) };
                (shown, branch, path.clone())
            })
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let projects = read.await;
        cx.update(|cx| {
            let named = |(name, branch, path): (String, Option<String>, PathBuf)| match branch {
                Some(branch) => {
                    (message("messages.IdeBundle", "action.reopen.project.display.name.with.branch", &[&name, &branch], cx), path)
                }
                None => (name, path),
            };
            let projects: Vec<_> = projects.into_iter().map(named).collect();
            let state = cx.default_global::<MainMenuContext>();
            if state.recent_projects != projects {
                state.recent_projects = projects;
                rebuild(cx);
            }
        });
    })
    .detach();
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

/// No project is open from now on: what is left are the projects to open.
pub(crate) fn no_project(cx: &mut App) {
    let state = cx.default_global::<MainMenuContext>();
    *state = MainMenuContext {
        recent_projects: std::mem::take(&mut state.recent_projects),
        is_outdated: state.is_outdated,
        ..Default::default()
    };
    refresh_recent_projects(cx);
    // Not in the window's update.
    cx.defer(rebuild);
}

/// Disables the menu's items that act on a project, if none is open.
pub fn require_project(entries: &mut [MenuEntry], cx: &App) {
    if cx.try_global::<MainMenuContext>().is_some_and(|state| state.asked.is_some()) {
        return;
    }
    for entry in entries {
        let MenuEntry::Item(item) = entry else { continue };
        match &mut item.submenu {
            Some(entries) => require_project(entries, cx),
            // What isn't ported stays marked.
            None => item.enabled &= works_without_project(&item.id) || BETWEEN_PROJECTS.contains(&item.id.as_ref()),
        }
    }
}

/// What works without a project in front, as long as others are open.
const BETWEEN_PROJECTS: [&str; 3] = ["NextProjectWindow", "PreviousProjectWindow", "CloseAllProjects"];

fn works_without_project(id: &str) -> bool {
    const WITHOUT: [&str; 15] = [
        "Exit",
        "About",
        "ShowSettings",
        "CheckForUpdate",
        "CreateLauncherScript",
        "ShowLog",
        "OpenFile",
        "NewScratchFile",
        "Vcs.VcsClone",
        "Git.Clone",
        "ToggleFullScreen",
        "MinimizeCurrentWindow",
        "ZoomCurrentWindow",
        "ViewToolBar",
        "FocusProjectList",
    ];
    WITHOUT.contains(&id) || id.starts_with(PROJECT_ACTION) || crate::workbench::is_menu_mode(id) || SidebarState::of_action(id).is_some()
}

pub(crate) fn rebuild(cx: &mut App) {
    if let Some(refresh) = cx.try_global::<RefreshMenus>().map(|refresh| refresh.0.clone()) {
        refresh(cx);
    }
}

/// How long the menu bar waits for more changes before it is rebuilt.
const REBUILD_DELAY: Duration = Duration::from_millis(100);

/// Rebuilds the menu bar once for all that changes in a while: every key typed may change what it shows, and rebuilding takes
/// longer than typing. IntelliJ looks at a menu's actions when it opens.
pub fn rebuild_soon(cx: &mut App) {
    if std::mem::replace(&mut cx.default_global::<MainMenuContext>().is_outdated, true) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(REBUILD_DELAY).await;
        cx.update(catch_up);
    })
    .detach();
}

/// Does a rebuild at once that is still to come.
pub fn catch_up(cx: &mut App) {
    if std::mem::take(&mut cx.default_global::<MainMenuContext>().is_outdated) {
        rebuild(cx);
        // Actions that the user has added to toolbars show the same state.
        if !jolt_settings::customization::Customization::schema(cx).is_empty() {
            cx.refresh_windows();
        }
    }
}

/// Reads the project's repository state in the background, then has the menu bar rebuilt, the current file and the recent projects
/// read too.
pub(crate) fn refresh(root: PathBuf, cx: &mut App) {
    let staging = crate::VcsSettings::get(cx).staging_area;
    forget_files(cx);
    cx.default_global::<MainMenuContext>().asked = Some(root.clone());
    let read = {
        let root = root.clone();
        cx.background_spawn(async move { FileContext::read(&root, false, staging) })
    };
    cx.spawn(async move |cx| {
        let context = read.await;
        cx.update(|cx| {
            let state = cx.default_global::<MainMenuContext>();
            if state.asked.as_ref() != Some(&root) {
                return;
            }
            state.root = Some(root);
            state.context = Some(Rc::new(context));
            read_file(cx);
            refresh_recent_projects(cx);
            rebuild(cx);
        });
    })
    .detach();
}

/// The same for the project at `root`, if the menu is that one's: an operation can end in a project that isn't the active one.
pub(crate) fn refresh_shown(root: &Path, cx: &mut App) {
    if cx.default_global::<MainMenuContext>().asked.as_deref() == Some(root) {
        refresh(root.to_owned(), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_actions_follow_selection_and_history() {
        let mut state = jolt_editor::EditMenuState {
            changes: Some((false, true)),
            change_selected: false,
            decorations: jolt_editor::Decorations { whitespaces: false, line_numbers: true, gutter_icons: true, indent_guides: true },
            breadcrumbs: Some(true),
            soft_wraps: false,
            can_fold: false,
            column_mode: false,
            selection: false,
            rich_copy: true,
            in_comparison: false,
            undo: false,
            redo: true,
            multiple_lines: true,
            can_fill: false,
            can_move_element: true,
            can_auto_indent: true,
            can_surround: true,
            can_insert_template: true,
            can_unwrap: true,
            markdown: None,
            can_fold_blocks: true,
            refactorings: Default::default(),
            structure: false,
            hierarchies: (false, false),
            documentation: false,
            comments: (true, false),
            in_search_field: false,
            problem: false,
            parameters: false,
        };
        let item = |id, state| present_edit_menu(id, "", state).unwrap();
        assert_eq!(item("EditorDuplicate", state).text, "Duplicate Line");
        let places = PlacesState { back: true, forward: false, last_edit: true, next_edit: false };
        assert_eq!(
            ["Back", "Forward", "JumpToLastChange", "JumpToNextChange", "Undo"].map(|id| places.enabled(id)),
            [Some(true), Some(false), Some(true), Some(false), None]
        );
        assert!(item("Vcs.RollbackChangedLines", state).visible && !item("Vcs.RollbackChangedLines", state).enabled);
        assert!(!item("VcsShowNextChangeMarker", state).enabled && item("VcsShowPrevChangeMarker", state).enabled);
        assert!(item("EditorToggleShowLineNumbers", state).checked && !item("EditorToggleShowWhitespaces", state).checked);
        assert!(!item("CollapseSelection", state).enabled && !item("ShowErrorDescription", state).enabled);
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

    #[gpui::test]
    fn the_menu_bar_is_rebuilt_once_for_many_changes(cx: &mut gpui::TestAppContext) {
        let rebuilt = Rc::new(std::cell::Cell::new(0));
        let count = rebuilt.clone();
        cx.update(|cx| cx.set_global(RefreshMenus(Rc::new(move |_| count.set(count.get() + 1)))));
        for name in ["Typing", "Backspace", "Backspace", "Typing"] {
            cx.update(|cx| set_undo([Some(name.to_owned()), None], cx));
        }
        assert_eq!(rebuilt.get(), 0);
        cx.advance_clock(REBUILD_DELAY);
        cx.run_until_parked_with_frame();
        assert_eq!(rebuilt.get(), 1);
        cx.update(|cx| {
            set_undo([None, None], cx);
            catch_up(cx);
        });
        assert_eq!(rebuilt.get(), 2);
    }
}
