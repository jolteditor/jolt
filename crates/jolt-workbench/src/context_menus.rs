// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from the update methods of these actions in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/actions/WeighingNewActionGroup.java
// - platform/lang-impl/src/com/intellij/ide/actions/CopyReferencePopup.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCopyPastProvider.java
// - platform/platform-impl/src/com/intellij/ide/actions/CopyAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CutAction.java
// - platform/lang-impl/src/com/intellij/find/actions/FindSelectionInPathAction.kt
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/CopyAsPlainTextAction.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/CopyAsRichTextAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/FileNameState.kt (checkFileNameInput)
// - platform/lang-impl/src/com/intellij/ide/actions/CreateDirectoryOrPackageHandler.java (checkInput)
// - platform/platform-impl/src/com/intellij/ide/actions/RevealFileAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/OpenInAssociatedApplicationAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsGroupsWrapper.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateToggleAction.java
// - plugins/git4idea/backend/src/actions/GitAdd.kt
// - plugins/git4idea/backend/src/index/actions/GitStageShowVersionAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ChangesViewPopupJumpToSource.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/AbstractCommitChangesAction.kt
// - plugins/git4idea/backend/src/index/actions/GitFileStatusNodeAction.kt
// - plugins/git4idea/backend/src/index/actions/StagingAreaOperation.kt
// - plugins/git4idea/backend/src/index/actions/GitStageStashFilesAction.kt
// - plugins/git4idea/backend/src/index/actions/GitStageConflictActions.kt
// - plugins/git4idea/backend/src/index/actions/GitStageDiffAction.kt
// - plugins/git4idea/backend/src/index/ui/GitStageTree.kt
// - plugins/git4idea/backend/src/actions/GitRemoveFromVcsAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateLocalFileAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/TabbedShowHistoryAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ignore/actions/IgnoreFileActionGroup.kt
// - platform/lvcs-impl/src/com/intellij/history/integration/ui/actions/LocalHistoryGroup.java

//! The IDE's popup menus for files: what the selection is (`DataContext`), and how each action
//! presents itself for it (`AnAction.update`): hidden where it does not apply, its text for the
//! selection, and disabled until Jolt does what it does.

use crate::bookmarks::BookmarkState;
use crate::files;
use crate::git::Repository;
use crate::log_filters;
use crate::opened_files;
use crate::scratches::CHANGE_LANGUAGE;
use crate::workers;
use futures::future::BoxFuture;
use gpui::{App, Context, Window};
use jolt_git::{FileStatus, RepositoryState};
use jolt_protocol::{FileExclusion, FindExclusion, FindGitRoots, GitFileState, GitRepositoryStatus, ReadGitFileState, WorkerPath};
use jolt_ui::files::FileKind;
use jolt_ui::input_popup::InputMessage;
use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, ActionTexts, MenuEntry, MenuIcon, MenuItem, present};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_util::strings::system_independent;

/// The selection a popup menu acts on (`CommonDataKeys.VIRTUAL_FILE`) and what the IDE knows about
/// it.
pub(crate) struct FileContext {
    pub path: MachinePathBuf,
    pub is_directory: bool,
    pub vcs: Option<VcsContext>,
    /// Whether the file's editor shows its annotation (`AnnotateToggleAction.isSelected`).
    pub annotated: bool,
    /// Whether it is the project's own folder.
    pub is_project_root: bool,
    /// Whether it isn't the file at `path` but a revision of it, or a tab without a file.
    pub is_revision: bool,
    /// The name that a tab without a file (a comparison or the log) goes by.
    pub tab_name: Option<gpui::SharedString>,
    /// The selected editor's file (`FileEditorManager.getSelectedFiles`), where it matters.
    pub active_editor: Option<MachinePathBuf>,
    /// All the selected files (`VIRTUAL_FILE_ARRAY`) when there are more than `path`.
    pub selection: Vec<MachinePathBuf>,
    /// What excludes the file, in the Project view.
    pub exclusion: Exclusion,
    /// The bookmark of what is selected.
    pub bookmark: BookmarkState,
    /// Whether there are files on the clipboard.
    pub can_paste: bool,
    /// The actions of [`crate::layout_code::Step::of`] that can be done to what is selected.
    pub layout_actions: Vec<crate::layout_code::Step>,
}

/// `MarkRootActionBase.RootsSelection`, of what is excluded.
#[derive(Clone, Default)]
pub(crate) struct Exclusion {
    pub excluded: bool,
    /// What excludes it, if that can be cancelled.
    pub cancel: Option<FileExclusion>,
}

/// The file's repository and its state there.
#[derive(Clone)]
pub(crate) struct VcsContext {
    /// The repository's folder.
    pub root: MachinePathBuf,
    /// The file's path from there.
    pub relative: MachinePathBuf,
    /// Whether it is the project's repository, whose log there is.
    pub has_log: bool,
    pub tracked: bool,
    pub untracked: bool,
    /// The changes git reports for the file, or for any file under a folder.
    pub statuses: Vec<FileStatus>,
    pub conflicted: bool,
    /// "Enable staging area" (`GitVcsApplicationSettings.isStagingAreaEnabled`).
    pub staging: bool,
    /// Whether git ignores the file (`ChangeListManager.isIgnoredFile`).
    pub ignored: bool,
    pub repository: GitRepositoryStatus,
}

impl VcsContext {
    /// For what the worker doesn't do.
    pub fn repository(&self, cx: &mut App) -> Option<Repository> {
        Repository::discover(&self.root, cx)
    }

    /// Whether there is something to annotate (`AnnotateLocalFileAction.isEnabled`): neither an unversioned file nor one that
    /// was added or is ignored.
    pub fn has_history(&self) -> bool {
        self.tracked && !self.ignored && !self.statuses.contains(&FileStatus::Added)
    }
}

/// What is known already of a repository, so that git needn't be asked for each of its files.
#[derive(Clone)]
pub(crate) struct KnownRepository {
    root: MachinePathBuf,
    status: GitRepositoryStatus,
}

/// What a file or folder is, and what git has of it: the part of a [`FileContext`] that is read where the project is.
#[derive(Clone, Default)]
pub(crate) struct FileInfo {
    is_directory: bool,
    vcs: Option<VcsContext>,
    /// What excludes it in a project.
    exclusion: Option<FileExclusion>,
}

impl FileInfo {
    /// Has it read. Nothing is known of the file if there is no answer.
    pub fn read(path: &MachinePath, known: Option<KnownRepository>, cx: &mut App) -> BoxFuture<'static, Self> {
        let staging = crate::VcsSettings::get(cx).staging_area;
        let root = known.as_ref().map(|known| workers::folder(&known.root));
        let answer = workers::ask(path, |path| ReadGitFileState { path, known: root }, cx);
        let machine = path.machine();
        Box::pin(async move { Self::of(&machine, answer.await.unwrap_or_default(), known, staging) })
    }

    /// Also with what excludes it in the project at `root`.
    pub fn read_in(root: &MachinePath, path: &MachinePath, cx: &mut App) -> BoxFuture<'static, Self> {
        let on_worker = workers::folder(path);
        let default_exclusions = crate::project_files::default_lines();
        let exclusion = workers::ask(root, |project| FindExclusion { project, path: on_worker, default_exclusions }, cx);
        let info = Self::read(path, None, cx);
        Box::pin(async move { Self { exclusion: exclusion.await.flatten(), ..info.await } })
    }

    fn of(machine: &Machine, state: GitFileState, known: Option<KnownRepository>, staging: bool) -> Self {
        let vcs = state.in_repository.and_then(|file| {
            let root = machine.path(&file.root);
            let (has_log, known) = known.map_or((true, None), |known| (known.root == root, Some(known.status)));
            Some(VcsContext {
                has_log,
                tracked: file.is_tracked,
                untracked: file.is_untracked,
                statuses: file.statuses,
                conflicted: file.is_conflicted,
                staging,
                ignored: file.is_ignored,
                repository: file.repository.or(known)?,
                relative: file.path.into(),
                root: root,
            })
        });
        Self { is_directory: state.is_folder, vcs, exclusion: None }
    }

    /// For what goes by the file alone.
    pub fn without_git(is_directory: bool) -> Self {
        Self { is_directory, vcs: None, exclusion: None }
    }

    pub fn is_in_repository(&self) -> bool {
        self.vcs.is_some()
    }

    /// `AnnotateLocalFileAction.isEnabled`
    pub fn has_history(&self) -> bool {
        self.vcs.as_ref().is_some_and(VcsContext::has_history)
    }
}

impl FileContext {
    /// What it says about its repository as a whole.
    pub fn known(&self) -> Option<KnownRepository> {
        let vcs = self.vcs.as_ref()?;
        Some(KnownRepository { root: vcs.root.clone(), status: vcs.repository })
    }

    pub fn new(path: &MachinePath, info: FileInfo, annotated: bool) -> Self {
        let FileInfo { is_directory, vcs, exclusion } = info;
        let exclusion = Exclusion { excluded: exclusion.is_some(), cancel: exclusion };
        Self { is_directory, vcs, exclusion, annotated, ..Self::of(path) }
    }

    /// A file as a commit has it: it isn't under version control itself.
    pub fn of_revision(path: &MachinePath) -> Self {
        Self { is_revision: true, ..Self::of(path) }
    }

    /// A tab that has no file.
    pub fn of_tab(path: &MachinePath, name: gpui::SharedString) -> Self {
        Self { is_revision: true, tab_name: Some(name), ..Self::of(path) }
    }

    /// A file of which no more is known.
    pub fn of(path: &MachinePath) -> Self {
        Self {
            path: path.to_path_buf(),
            is_directory: false,
            vcs: None,
            annotated: false,
            is_project_root: false,
            is_revision: false,
            tab_name: None,
            active_editor: None,
            selection: Vec::new(),
            exclusion: Default::default(),
            bookmark: Default::default(),
            can_paste: false,
            layout_actions: Vec::new(),
        }
    }

    /// The files and folders it is about.
    pub fn paths(&self) -> &[MachinePathBuf] {
        if self.selection.is_empty() { std::slice::from_ref(&self.path) } else { &self.selection }
    }

    /// Whether the history of `paths`, which start with this one, can be shown (`TabbedShowHistoryAction.isEnabled`): that of a
    /// file that git has, or of folders.
    pub fn can_show_history(&self, paths: &[MachinePathBuf], cx: &App) -> bool {
        self.vcs.as_ref().is_some_and(|vcs| match paths {
            [_] if self.is_file() => vcs.has_history(),
            _ => vcs.has_log && !vcs.ignored && log_filters::of_folders(&vcs.root, paths, |path| files::is_folder(path, cx)).is_some(),
        })
    }

    fn is_file(&self) -> bool {
        !self.is_directory
    }
}

/// `ActionPlaces.PROJECT_VIEW_POPUP`.
const PROJECT_VIEW_POPUP: &str = "ProjectViewPopup";

/// What New has in the project at `root`. Where the scratch files are the project, File and Scratch File would make one in the same
/// folder, so only File is there.
fn new_group(entries: Vec<MenuEntry>, root: Option<&MachinePath>) -> Vec<MenuEntry> {
    let is_scratch = root.is_some_and(crate::scratches::is_place);
    let is_left_out = |entry: &MenuEntry| is_scratch && matches!(entry, MenuEntry::Item(item) if item.id == "NewScratchFile");
    entries.into_iter().filter(|entry| !is_left_out(entry)).collect()
}

/// The Project view's popup menu (`IdeActions.GROUP_PROJECT_VIEW_POPUP`) for a file or folder of the project at `root`.
pub(crate) fn project_view_menu(context: &FileContext, root: &MachinePath, cx: &App) -> Vec<MenuEntry> {
    let new_group = new_group(ActionGroups::entries_at("NewGroup", PROJECT_VIEW_POPUP, cx), Some(root));
    let git_group = ActionGroups::entries_at("Git.ContextMenu", PROJECT_VIEW_POPUP, cx);
    present(ActionGroups::entries_at("ProjectViewPopupMenu", PROJECT_VIEW_POPUP, cx), &|item| match item.id.as_ref() {
        id if crate::bookmarks::is_action(id) => context.bookmark.present_item(item, cx),
        CHANGE_LANGUAGE => present_change_language(item, context, cx),
        _ => present_project_view(item, context, &new_group, &git_group, cx),
    })
}

/// Adds the action that takes files opened alone off their list, after the one that deletes them.
pub(crate) fn add_remove_opened(entries: &mut Vec<MenuEntry>) {
    let is_delete = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.id == "$Delete");
    let place = entries.iter().position(is_delete).map_or(entries.len(), |place| place + 1);
    entries.insert(place, MenuEntry::Item(MenuItem::new(opened_files::REMOVE, opened_files::REMOVE_TEXT)));
}

/// `ScratchChangeLanguageAction.update`: for scratch files.
fn present_change_language(item: &mut MenuItem, context: &FileContext, cx: &App) -> bool {
    let Some(text) = crate::scratches::change_language_text(context.paths(), cx) else { return false };
    item.text = text.into();
    item.set_enabled(true);
    true
}

/// The main menu's New (`NewActionGroup` with `WeighingNewActionGroup`): what the Project view's has, `ActionPlaces.MAIN_MENU`'s
/// texts.
pub(crate) fn new_menu(root: Option<&MachinePath>, cx: &App) -> Vec<MenuEntry> {
    present(new_group(ActionGroups::entries_at("NewGroup", "MainMenu", cx), root), &|item| match item.id.as_ref() {
        "NewFile" => {
            item.set_enabled(true);
            true
        }
        // `NewFileAction.updatePresentationTextAndIcon`.
        "NewScratchFile" => {
            let text = ActionTexts::message("messages.ActionsBundle", "action.NewScratchFile.text.with.new", &[], cx);
            item.text = text.unwrap_or_else(|| item.text.clone());
            item.set_enabled(true);
            true
        }
        // `CreateDirectoryOrPackageAction.update`.
        "NewDir" => {
            item.text = "Directory".into();
            item.set_enabled(true);
            true
        }
        _ => false,
    })
}

pub(crate) fn new_items(context: &FileContext, root: &MachinePath, cx: &App) -> Vec<jolt_ui::list_popup::ListEntry> {
    let entries = new_group(ActionGroups::entries("NewGroup", cx), Some(root));
    let items = present(entries, &|item| present_project_view(item, context, &[], &[], cx) && item.enabled);
    jolt_ui::list_popup::from_menu(items)
}

fn present_project_view(item: &mut MenuItem, context: &FileContext, new_group: &[MenuEntry], git_group: &[MenuEntry], cx: &App) -> bool {
    let file = context.is_file();
    let extension = context.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match item.id.as_ref() {
        id if is_for_this_computer(id, &context.path) => return false,
        // `WeighingNewActionGroup`: the "New" group's actions.
        "WeighingNewGroup" => {
            item.text = "New".into();
            item.submenu = Some(new_group.to_vec());
        }
        "NewFile" => {
            item.set_enabled(true);
            item.icon = MenuIcon::Path(jolt_ui::icons::file_types::TEXT.into())
        }
        // `ScratchFileActions.NewFileAction`: its plain text inside the New popup
        // (`isActionInNewPopupMenu`), "New Scratch File" elsewhere.
        "NewScratchFile" => {
            item.text = "Scratch File".into();
            item.set_enabled(true);
            item.icon = MenuIcon::Path(jolt_ui::icons::file_types::TEXT.into())
        }
        "NewDir" => {
            item.icon = MenuIcon::Path(jolt_ui::icons::nodes::FOLDER.into());
            item.text = "Directory".into();
            item.set_enabled(true);
        }
        // `CopyPasteDelegator.isCutEnabled` and `isCopyEnabled`.
        "$Cut" => {
            item.set_enabled(!context.is_project_root && crate::workbench::can_move(context.paths(), |path| files::is_folder(path, cx)))
        }
        "$Copy" => item.set_enabled(true),
        "FindUsages" | "ShowUsages" => {}
        id if let Some(step) = crate::layout_code::Step::of(id) => {
            let is_available = context.layout_actions.contains(&step);
            item.set_enabled(is_available);
            return is_available;
        }
        // `SynchronizeCurrentFileAction`: the selected files read again from disk.
        "SynchronizeCurrentFile" => item.set_enabled(true),
        CHANGE_LANGUAGE => return false,
        // `RenameElementAction` on a file or folder: the Rename dialog.
        "RenameElement" => item.set_enabled(true),
        // `CopyReferencePopup` performs itself: it lists the paths in a popup of its own.
        "CopyReferencePopupGroup" => {
            item.submenu = None;
            item.set_enabled(true);
        }
        // The paste group shows as Paste when its other actions do not apply.
        "PasteGroup" => {
            item.set_enabled(context.can_paste);
            if let Some(paste) = paste_action(item) {
                item.shortcut = paste.shortcut;
                item.icon = paste.icon;
            }
            item.submenu = None;
        }
        "ChangesView.ApplyPatch" => return matches!(extension.as_str(), "patch" | "diff"),
        // Find and Replace in Files act on a folder.
        "FindInPath" | "ReplaceInPath" => {
            item.set_enabled(!file);
            return !file;
        }
        // Rename is in the menu itself, and Inline (`BaseRefactoringAction.hideOrDisableAction`)
        // hides in popups where it can't run, as on files and folders.
        "RefactoringMenu" => {
            item.set_enabled(true);
            item.text = "Refactor".into();
            if let Some(children) = &mut item.submenu {
                children.retain(|child| !matches!(child, MenuEntry::Item(child) if child.id == "RenameElement" || child.id == "Inline"));
            }
        }
        "SafeDelete" => {}
        "CopyElement" | "Move" => {
            let paths = context.paths();
            let folders = paths.iter().filter(|path| files::is_folder(path, cx)).count();
            item.text = crate::workbench::action_text(&item.id, paths.len() - folders, folders).into();
            item.set_enabled(if item.id == "Move" {
                // The project's own folder can't move while it is open.
                !context.is_project_root && crate::workbench::can_move(paths, |path| files::is_folder(path, cx))
            } else {
                crate::workbench::can_copy(paths)
            });
        }
        "popup@ExpandableBookmarkContextMenu" => item.set_enabled(true),
        // `DeleteAction`: not the project's own folder.
        "$Delete" => {
            item.text = "Delete\u{2026}".into();
            item.set_enabled(true);
            return !context.is_project_root;
        }
        "OpenInRightSplit" => {
            item.set_enabled(file);
            return file;
        }
        "OverrideFileTypeAction" => return file,
        // `ShowFilePathAction.getFile`: for one file.
        "ShowFilePath" if context.paths().len() > 1 => return false,
        "RevealGroup" | "RevealIn" | "OpenInAssociatedApplication" | "ShowFilePath" | OPEN_IN_TERMINAL => present_open_in(item, true, cx),
        // `InspectCodeAction`: any selection in a project.
        "InspectCode" => {}
        // `CompareFileWithEditorAction`: a file other than the selected editor's.
        "CompareFileWithEditor" => return file && context.active_editor.as_deref().is_some_and(|editor| editor != context.path),
        // `MarkRootActionBase`'s group: a folder's source root types, or excluding the file.
        "MarkRootGroup" => {
            item.text = if file { "Mark File As" } else { "Mark Directory As" }.into();
            let mut roots: Vec<(&str, &str)> = Vec::new();
            // No source root for a module's own excluded folder (`mySelectedExcludeRoots`).
            if !file && context.exclusion.cancel != Some(FileExclusion::Module) {
                roots.extend([
                    ("MarkSourceRootAction", "Sources Root"),
                    ("MarkSourceRootAction", "Test Sources Root"),
                    ("MarkSourceRootAction", "Resources Root"),
                    ("MarkSourceRootAction", "Test Resources Root"),
                    ("MarkGeneratedSourceRoot", "Generated Sources Root"),
                ]);
            }
            if context.exclusion.cancel.is_some() {
                roots.push(("UnmarkRoot", "Cancel Exclusion"));
            } else if !context.exclusion.excluded {
                roots.push(("MarkExcludeRoot", "Excluded"));
            }
            if roots.is_empty() {
                return false;
            }
            item.submenu = Some(roots.into_iter().map(|(id, text)| MenuEntry::Item(MenuItem::new(id, text))).collect());
        }
        // The project's own folder goes in the module's file, which Jolt doesn't write.
        "MarkExcludeRoot" if !context.is_project_root => item.set_enabled(true),
        "UnmarkRoot" => item.set_enabled(true),
        "MarkSourceRootAction" | "MarkGeneratedSourceRoot" | "MarkExcludeRoot" => {
            item.enabled = false;
            item.unported = true;
        }
        "LocalHistory" | "LocalHistory.ShowHistory" | "LocalHistory.ShowProjectHistory" | "RecentChanges" | "LocalHistory.PutLabel" => {}
        // `VcsGroupsWrapper`: the file's version control's own group.
        "VcsFileGroupPopup" => {
            if context.vcs.is_none() {
                return false;
            }
            item.text = "Git".into();
            item.submenu = Some(git_group.to_vec());
        }
        "CompareTwoFiles" => {
            item.set_enabled(true);
            item.text = "Compare With\u{2026}".into()
        }
        // The Git group's actions, under it.
        _ => return present_git(item, context, cx),
    }
    // A group shows its actions even while they do not run.
    if item.submenu.is_some() {
        item.set_enabled(true);
    }
    true
}

/// `ActionPlaces.STRUCTURE_VIEW_POPUP`.
const STRUCTURE_VIEW_POPUP: &str = "StructureViewPopup";

/// The navigation bar's popup menu (`NavBarContextMenuActionGroup`: `NavbarPopupMenu`) for a file or folder, or for a symbol
/// in the file.
pub(crate) fn nav_bar_menu(context: &FileContext, is_symbol: bool, cx: &App) -> Vec<MenuEntry> {
    let new_group = ActionGroups::entries_at("NewGroup", NAVIGATION_BAR_POPUP, cx);
    let git_group = ActionGroups::entries_at("Git.ContextMenu", NAVIGATION_BAR_POPUP, cx);
    present(ActionGroups::entries_at("NavbarPopupMenu", NAVIGATION_BAR_POPUP, cx), &|item| match item.id.as_ref() {
        "EditSource" => {
            item.set_enabled(true);
            true
        }
        _ if is_symbol => present_symbol(item, context, &git_group, cx),
        "ShowFilePath" if context.path.as_local().is_some() => {
            present_open_in(item, false, cx);
            true
        }
        // With Rename and Inline in it, which the Project view's leaves out.
        "RefactoringMenu" => {
            item.text = "Refactor".into();
            item.set_enabled(true);
            true
        }
        "RenameFile" => {
            item.set_enabled(true);
            context.is_file()
        }
        "Inline" => {
            item.set_enabled(false);
            true
        }
        CHANGE_LANGUAGE => present_change_language(item, context, cx),
        _ => present_project_view(item, context, &new_group, &git_group, cx),
    })
}

/// `ActionPlaces.NAVIGATION_BAR_POPUP`.
const NAVIGATION_BAR_POPUP: &str = "NavBar";

/// The Structure tool window's popup menu (`IdeActions.GROUP_STRUCTURE_VIEW_POPUP`) for a file. A server's symbols
/// aren't elements that can be searched for, renamed, copied or compared.
pub(crate) fn structure_view_menu(context: &FileContext, selected: bool, cx: &App) -> Vec<MenuEntry> {
    let git_group = ActionGroups::entries_at("Git.ContextMenu", STRUCTURE_VIEW_POPUP, cx);
    present(ActionGroups::entries_at("StructureViewPopupMenu", STRUCTURE_VIEW_POPUP, cx), &|item| match item.id.as_ref() {
        "EditSource" => {
            item.set_enabled(selected);
            true
        }
        _ => present_symbol(item, context, &git_group, cx),
    })
}

/// `ActionPlaces.BOOKMARKS_VIEW_POPUP`.
const BOOKMARKS_VIEW_POPUP: &str = "BookmarksPopup";

/// The Bookmarks tool window's popup menu (`ContextMenuActionGroup`), with `context` for the file that is selected.
pub(crate) fn bookmarks_menu(view: &crate::bookmarks::BookmarksView, context: Option<&FileContext>, cx: &App) -> Vec<MenuEntry> {
    if let Some(context) = context.filter(|_| view.is_in_folder(cx)) {
        return bookmarked_folder_menu(context, cx);
    }
    let mut entries = ActionGroups::entries_at("Bookmarks.ToolWindow.PopupMenu", BOOKMARKS_VIEW_POPUP, cx);
    if !view.is_list_selected(cx) {
        for group in ["AnalyzeMenu", "ProjectViewPopupMenuRunGroup", "VersionControlsGroup"] {
            entries.push(MenuEntry::Separator);
            entries.extend(ActionGroups::entries_at(group, BOOKMARKS_VIEW_POPUP, cx));
        }
    }
    let git_group = ActionGroups::entries_at("Git.ContextMenu", BOOKMARKS_VIEW_POPUP, cx);
    present(entries, &|item| match item.id.as_ref() {
        id if id.starts_with("BookmarksView.") || id == "OpenBookmarkGroup" => view.present(item, cx),
        CHANGE_LANGUAGE => context.is_some_and(|context| present_change_language(item, context, cx)),
        _ => context.is_some_and(|context| present_project_view(item, context, &[], &git_group, cx)),
    })
}

/// The menu of what is inside a bookmarked folder: the Project view's, with what the Bookmarks view gives no data for
/// disabled (`BookmarksView.uiDataSnapshot`, `AnActionEvent.contextBookmark`).
fn bookmarked_folder_menu(context: &FileContext, cx: &App) -> Vec<MenuEntry> {
    let new_group = ActionGroups::entries_at("NewGroup", BOOKMARKS_VIEW_POPUP, cx);
    let git_group = ActionGroups::entries_at("Git.ContextMenu", BOOKMARKS_VIEW_POPUP, cx);
    present(ActionGroups::entries_at("ProjectViewPopupMenu", BOOKMARKS_VIEW_POPUP, cx), &|item| match item.id.as_ref() {
        // `BookmarksDeleteProvider` deletes bookmarks only.
        "$Delete" => false,
        "$Cut" | "$Copy" | "PasteGroup" | "popup@ExpandableBookmarkContextMenu" => {
            present_project_view(item, context, &new_group, &git_group, cx);
            item.set_enabled(false);
            true
        }
        id if crate::bookmarks::is_action(id) => {
            item.set_enabled(false);
            true
        }
        CHANGE_LANGUAGE => present_change_language(item, context, cx),
        _ => present_project_view(item, context, &new_group, &git_group, cx),
    })
}

/// Speed Search in the options of a tool window with a tree (`TreeSpeedSearch`, `SpeedSearchAction`).
pub(crate) fn speed_search_entry(enabled: bool, cx: &App) -> MenuEntry {
    let mut search = MenuItem::new("SpeedSearch", ActionTexts::text("SpeedSearch", None, cx).unwrap_or_default());
    search.icon = MenuIcon::Path("expui/general/search.svg".into());
    // `SpeedSearchAction.update` appends ActionsBundle's `action.SpeedSearch.shortcutTextSuffix` to Find's.
    search.shortcut = ActionShortcuts::text("Find", cx).map(|key| format!("{key} or any symbol").into());
    search.set_enabled(enabled);
    MenuEntry::Item(search)
}

/// An action on a server's symbol in the file `context` is about, which does nothing where it would act on the symbol.
fn present_symbol(item: &mut MenuItem, context: &FileContext, git_group: &[MenuEntry], cx: &App) -> bool {
    match item.id.as_ref() {
        "FindUsages" | "RenameElement" | "$Cut" | "$Copy" => {
            item.set_enabled(false);
            true
        }
        "RefactoringMenu" => {
            item.text = "Refactor".into();
            item.set_enabled(false);
            true
        }
        // For files chosen in a view of files only.
        "OpenInRightSplit" => false,
        "PasteGroup" => {
            present_project_view(item, context, &[], git_group, cx);
            item.set_enabled(false);
            true
        }
        _ => present_project_view(item, context, &[], git_group, cx),
    }
}

/// The Hierarchy tool window's popup menu for an item of the file `context` is about (`CallHierarchyPopupMenu` and
/// `TypeHierarchyPopupMenu`): `kind` says what the item is, and `other` that the hierarchy isn't its own.
pub(crate) fn hierarchy_menu(context: &FileContext, relation: jolt_lsp::Relation, kind: &str, other: bool, cx: &App) -> Vec<MenuEntry> {
    use jolt_lsp::Relation;
    let (group, place) = if relation.is_of_types() {
        ("TypeHierarchyPopupMenu", "TypeHierarchyViewPopup")
    } else {
        ("CallHierarchyPopupMenu", "CallHierarchyViewPopup")
    };
    let git_group = ActionGroups::entries_at("Git.ContextMenu", place, cx);
    let base = ActionTexts::message("messages.IdeBundle", "action.base.on.this.0", &[kind], cx).unwrap_or_default();
    present(ActionGroups::entries_at(group, place, cx), &|item| match item.id.as_ref() {
        "EditSource" => {
            item.set_enabled(true);
            true
        }
        "TypeHierarchyBase.BaseOnThisType" | "CallHierarchy.BaseOnThisMethod" => {
            item.text = base.clone();
            item.set_enabled(other);
            true
        }
        // A server knows no view of both.
        "TypeHierarchy.Class" => false,
        id @ ("TypeHierarchy.Subtypes" | "TypeHierarchy.Supertypes") => {
            let shown = relation == if id == "TypeHierarchy.Subtypes" { Relation::Subtypes } else { Relation::Supertypes };
            item.set_enabled(true);
            item.icon = if shown { MenuIcon::Checked } else { MenuIcon::Unchecked };
            true
        }
        "FindUsages" | "$Delete" | "ReformatCode" | "OptimizeImports" => {
            item.enabled = false;
            true
        }
        "RefactoringMenu" => {
            item.text = "Refactor".into();
            item.enabled = false;
            true
        }
        _ => present_project_view(item, context, &[], &git_group, cx),
    })
}

/// The popup menu of a terminal (`TerminalEditorFactory`).
pub(crate) fn terminal_menu(is_enabled: &dyn Fn(&str) -> bool, cx: &App) -> Vec<MenuEntry> {
    const GROUP: &str = "Terminal.ReworkedTerminalContextMenu";
    present(ActionGroups::entries_at(GROUP, GROUP, cx), &|item| {
        let id = item.id.clone();
        item.set_enabled(is_enabled(&id) || id.as_ref() == "Terminal.PasteFromHistory");
        true
    })
}

/// EditorImpl.DefaultPopupHandler uses EditorPopupMenu with ActionPlaces.EDITOR_POPUP.
/// The generic inspection popup uses a different place, which always shows Cut and Copy.
/// The editor's popup menu (`EditorPopupMenu`), and the ids of its file actions (the version
/// control group's), which act on the editor's file.
pub(crate) fn editor_menu(
    can_fold: bool,
    selection: bool,
    column_mode: bool,
    refactorings: jolt_editor::Refactorings,
    file: Option<&FileContext>,
    cx: &App,
) -> (Vec<MenuEntry>, std::collections::HashSet<gpui::SharedString>) {
    let git_group = ActionGroups::entries_at("Git.ContextMenu", "EditorPopup", cx);
    let mut file_actions = std::collections::HashSet::new();
    collect_ids(&git_group, &mut file_actions);
    file_actions.insert(CHANGE_LANGUAGE.into());
    let entries = present(ActionGroups::entries_at("EditorPopupMenu", "EditorPopup", cx), &|item| {
        match item.id.as_ref() {
            id if file.is_some_and(|file| file.is_revision) && needs_local_file(id) => false,
            id if file.is_some_and(|file| is_for_this_computer(id, &file.path)) => false,
            "CollapseSelection" => {
                item.set_enabled(can_fold);
                true
            }
            CHANGE_LANGUAGE => file.is_some_and(|file| present_change_language(item, file, cx)),
            // `VcsGroupsWrapper`: the file's version control's own group.
            "VcsFileGroupPopup" => {
                if file.is_none_or(|file| file.vcs.is_none()) {
                    return false;
                }
                item.text = "Git".into();
                item.submenu = Some(git_group.clone());
                item.set_enabled(true);
                true
            }
            // `SelectedBlockHistoryAction`: the editor's selected lines, or its caret's.
            "Vcs.ShowHistoryForBlock" => file.is_some_and(|file| file.vcs.as_ref().is_some_and(|vcs| vcs.tracked)),
            id if file_actions.contains(id) => file.is_some_and(|file| present_git(item, file, cx)),
            "CopyAsRichText" => {
                item.set_enabled(true);
                selection && !jolt_editor::GeneralSettings::get(cx).rich_copy
            }
            // `RefactoringQuickListPopupAction.update`.
            "Refactorings.QuickListPopupAction" => false,
            "IntroduceActionsGroup" => {
                item.set_enabled(true);
                true
            }
            id if crate::refactor_this::HIDDEN.contains(&id) || id == "SafeDelete" => false,
            id if let Some(text) = crate::refactor_this::file_action_text(id) => {
                item.text = text.into();
                item.set_enabled(true);
                true
            }
            id if refactorings.enabled(id).is_some() => {
                let enabled = refactorings.enabled(id) == Some(true);
                // `BaseRefactoringAction.hideOrDisableAction`.
                let shown = enabled || matches!(id, "RenameElement" | "ReformatCode" | "OptimizeImports");
                item.set_enabled(enabled);
                shown
            }
            "RevealGroup" | "RevealIn" | "OpenInAssociatedApplication" | "ShowFilePath" | OPEN_IN_TERMINAL => {
                present_open_in(item, false, cx);
                true
            }
            _ => present_editor(item, selection, column_mode),
        }
    });
    let entries = entries.into_iter().map(|entry| match entry {
        MenuEntry::Item(mut item) if item.id == "RefactoringMenu" => {
            item.submenu = item.submenu.map(crate::refactor_this::in_editor_menu);
            MenuEntry::Item(item)
        }
        entry => entry,
    });
    (entries.collect(), file_actions)
}

fn collect_ids(entries: &[MenuEntry], ids: &mut std::collections::HashSet<gpui::SharedString>) {
    for entry in entries {
        if let MenuEntry::Item(item) = entry {
            ids.insert(item.id.clone());
            if let Some(children) = &item.submenu {
                collect_ids(children, ids);
            }
        }
    }
}

fn present_editor(item: &mut MenuItem, selection: bool, column_mode: bool) -> bool {
    match item.id.as_ref() {
        // CutAction / CopyAction consult isCutVisible / isCopyVisible only in the editor popup.
        "$Cut" | "$Copy" | "CopyAsPlainText" | "$SearchWeb" | "FindSelectionInPath" => {
            item.set_enabled(selection);
            return selection;
        }
        "$Paste" | "EditorPasteSimple" | "CopyReference" | "Copy.Paste.Special" => item.set_enabled(true),
        // `ShowSelectionHistoryAction`: shown in the editor, for its selection.
        "LocalHistory.ShowSelectionHistory" => {}
        "EditorToggleColumnMode" => {
            item.set_enabled(true);
            item.icon = if column_mode { MenuIcon::Checked } else { MenuIcon::Unchecked };
        }
        "ShowIntentionActions" | "CompareClipboardWithSelection" => item.set_enabled(true),
        // `GenerateAction`'s popup has no generators without language support.
        "Generate" => {
            item.set_enabled(true);
            item.unported = true;
        }
        "PasteMultiple" => item.set_enabled(true),
        "EditorPopupMenu.GoTo" | "FoldingGroup" | "RefactoringMenu" | "LocalHistory" => item.set_enabled(true),
        "ShowNavBar" => item.text = "Navigation Bar".into(), // action.ShowNavBar.ShortText
        "GotoDeclaration" | "GotoImplementation" | "GotoTypeDeclaration" | "GotoRelated" | "FindUsages" | "ShowUsages" => {
            item.set_enabled(true)
        }
        crate::file_structure_popup::ACTION => item.set_enabled(true),
        "GotoSuperMethod"
        | "CollapseBlock"
        | "LocalHistory.ShowHistory"
        | "LocalHistory.ShowProjectHistory"
        | "LocalHistory.PutLabel"
        | "RecentChanges" => {}
        id if jolt_editor::FOLDING_ACTIONS.contains(&id) => item.set_enabled(true),
        id if id.starts_with("Expand") || id.starts_with("Collapse") => item.set_enabled(item.submenu.is_some()),
        _ => return false,
    }
    true
}

/// `RevealFileInReworkedTerminalAction`.
pub(crate) const OPEN_IN_TERMINAL: &str = "Terminal.OpenInReworkedTerminal";

/// The Open In group (`RevealGroup`); `path_popup` where `ShowFilePathAction` calls itself "Path
/// Popup" (the Project view's, editor tabs' and bookmarks' popups).
fn present_open_in(item: &mut MenuItem, path_popup: bool, cx: &App) {
    match item.id.as_ref() {
        "RevealGroup" | "OpenInAssociatedApplication" => item.set_enabled(true),
        OPEN_IN_TERMINAL => {
            // `RevealInPopup`, the place of the group.
            item.text = ActionTexts::text(OPEN_IN_TERMINAL, Some("RevealInPopup"), cx).unwrap_or_else(|| item.text.clone());
            item.set_enabled(true);
        }
        "RevealIn" => {
            item.text = jolt_settings::file_manager_name().into();
            item.set_enabled(true);
        }
        "ShowFilePath" => {
            if path_popup {
                item.text = "Path Popup".into();
            }
            item.set_enabled(true);
        }
        _ => {}
    }
}

/// An editor tab a popup menu acts on (`EditorWindow.DATA_KEY` and the tab's file) and the tabs
/// around it.
pub(crate) struct TabContext {
    /// The path the tab is found by.
    pub tab: MachinePathBuf,
    pub file: FileContext,
    pub tabs: crate::main_menu::TabsState,
}

/// An editor tab's popup menu (`IdeActions.GROUP_EDITOR_TAB_POPUP`).
pub(crate) fn editor_tab_menu(context: &TabContext, cx: &App) -> Vec<MenuEntry> {
    let git_group = ActionGroups::entries_at("Git.ContextMenu", "EditorTabPopup", cx);
    present(ActionGroups::entries_at("EditorTabPopupMenu", "EditorTabPopup", cx), &|item| present_editor_tab(item, context, &git_group, cx))
}

/// The popup of the button at the end of the tabs, whose group is `group`.
pub(crate) fn entry_point_menu(group: &str, context: &TabContext, cx: &App) -> Vec<MenuEntry> {
    present(ActionGroups::entries(group, cx), &|item| match item.id.as_ref() {
        "RecentFilesFallback" => false,
        "RecentFiles" | "RecentLocations" | "GotoFile" | "BookmarkOpenTabs" => {
            item.set_enabled(true);
            true
        }
        _ => present_editor_tab(item, context, &[], cx),
    })
}

/// Whether an action isn't for a file's revision or a tab without a file, which is no file on the disk (`RenameFileAction`, `LocalHistoryGroup`,
/// `RevealFileAction.findLocalFile`).
fn needs_local_file(id: &str) -> bool {
    matches!(id, "RenameFile" | "OverrideFileTypeAction" | "LocalHistory" | "RevealIn" | "OpenInAssociatedApplication")
}

/// Whether an action opens a file in another application, and `path` is on a server, where none of this computer finds it
/// (`RevealFileAction.findLocalFile`, `ShowFilePathAction.getFile`).
fn is_for_this_computer(id: &str, path: &MachinePath) -> bool {
    path.as_local().is_none() && matches!(id, "RevealIn" | "OpenInAssociatedApplication" | "ShowFilePath")
}

/// The entry that shows a folder in the system's file manager ([`reveal`]), unless it is on a server.
pub(crate) fn reveal_entry(path: &MachinePath) -> Option<MenuEntry> {
    path.as_local().map(|_| MenuEntry::Item(MenuItem::new("RevealIn", reveal_text())))
}

fn present_editor_tab(item: &mut MenuItem, context: &TabContext, git_group: &[MenuEntry], cx: &App) -> bool {
    if let Some(enabled) = context.tabs.enabled(&item.id) {
        let enabled = enabled
            && match item.id.as_ref() {
                // `CloseAllUnpinnedEditorsAction.isActionEnabled`: from a popup menu, only where some are pinned.
                "CloseAllUnpinnedEditors" => context.tabs.has_pins,
                // `SplitterAction.UnsplitAll.update`.
                "UnsplitAll" => context.tabs.groups > 2,
                _ => true,
            };
        item.set_enabled(enabled);
        if let Some(text) = context.tabs.text(&item.id, cx) {
            item.text = text.into();
        }
        // `CloseEditorsActionBase.update`: from a popup menu, shown only while it has tabs to close.
        return enabled || matches!(item.id.as_ref(), "CloseContent" | "CloseAllEditorsButActive" | "CloseAllEditors");
    }
    match item.id.as_ref() {
        id if context.file.is_revision && needs_local_file(id) => return false,
        id if is_for_this_computer(id, &context.file.path) => return false,
        // Its actions are for local files (`contextBookmark`), and a group without any is disabled.
        id if context.file.is_revision && (id == "popup@ExpandableBookmarkContextMenu" || crate::bookmarks::is_action(id)) => {
            item.set_enabled(false);
        }
        id if crate::bookmarks::is_action(id) => return context.file.bookmark.present_item(item, cx),
        // A tool window's tab moved into the editor.
        "MoveToolWindowTabFromEditorToToolWindowAction" => return false,
        // The welcome screen's, a diff editor's and template languages' actions.
        "WelcomeSaveFileAction" | "WelcomeFileChangeLanguage" | "CopyPaths" | "CopyReference" | "ChangeTemplateDataLanguage" => {
            return false;
        }
        id if id.starts_with("Vcs.Diff.") || id.starts_with("Vcs.CombinedDiff.") => return false,
        "ConfigureEditorTabs" => item.set_enabled(true),
        "EditSourceInNewWindow" => item.set_enabled(true),
        CHANGE_LANGUAGE => return present_change_language(item, &context.file, cx),
        // Files of unknown types have their own.
        "AssociateWithFileType" | "ReverteOverrideFileTypeAction" | "OpenInRightSplit" => return false,
        // `RenameFileAction`: the Rename dialog for the file.
        "RenameFile" => item.set_enabled(true),
        // The file's own actions, as the Project view presents them.
        _ => return present_project_view(item, &context.file, &[], git_group, cx),
    }
    true
}

/// The Git group's actions for a file or folder (`Git.ContextMenu`).
fn present_git(item: &mut MenuItem, context: &FileContext, cx: &App) -> bool {
    let Some(vcs) = &context.vcs else { return false };
    let file = context.is_file();
    match item.id.as_ref() {
        // `CommitFilesAction` gives way to the staging area's actions.
        "CheckinFiles" => {
            item.text = if file { "Commit File\u{2026}" } else { "Commit Directory\u{2026}" }.into();
            return !vcs.staging;
        }
        // `ScheduleForAdditionAction` with `GitAdd.isStatusForAddition`: an unversioned file, or a
        // folder that isn't ignored, since git doesn't version folders (`isFileUnversioned`).
        "Git.Add" => {
            item.set_enabled(
                vcs.untracked
                    || (context.is_directory && !vcs.ignored)
                    || vcs.statuses.iter().any(|status| {
                        matches!(status, FileStatus::Modified | FileStatus::Conflict | FileStatus::Added | FileStatus::Deleted)
                    }),
            );
        }
        // `GitIgnoreFileActionGroup` (`IgnoreFileActionGroup.createActionsFor`).
        "Git.Ignore.File" => {
            let unversioned = vcs.untracked || (context.is_directory && !vcs.ignored);
            return unversioned && present_ignore_group(item, context.paths(), &vcs.root, cx);
        }
        id if is_ignore_action(id) => {}
        "Git.RemoveFromVcs" => {
            item.set_enabled(true);
            return vcs.tracked;
        }
        "Annotate" => {
            return present_annotate(item, file && vcs.has_history(), context.annotated);
        }
        // `CompareWithTheSameVersionAction` (`AbstractShowDiffAction.updateDiffAction`): shown with a
        // version control that diffs, enabled for one file it tracks (`fileInVcsByFileStatus`:
        // neither unversioned, added nor ignored), changed or not.
        "Compare.SameVersion" => {
            item.text = "Show Diff".into();
            item.set_enabled(file && vcs.tracked && !vcs.statuses.contains(&FileStatus::Added));
        }
        // `CompareWithSelectedRevisionAction` and `ShowBaseRevisionAction`: shown for files and
        // folders alike.
        "Compare.Selected" | "Show.Current.Revision" => {}
        // `GitCompareWithRefAction`: shown with Git, for files it tracks.
        "Git.CompareWithBranch" => {}
        "Vcs.ShowTabbedFileHistory" => item.set_enabled(context.can_show_history(context.paths(), cx)),
        // `RollbackAction.update`: shown with a version control, enabled while the project has
        // changes anywhere (`hasReversibleFiles`); for a selection without changes it offers them
        // all.
        "ChangesView.Revert" => {
            item.text = "Rollback\u{2026}".into();
            item.set_enabled(vcs.repository.has_changes);
        }
        // `GitStageShowVersionAction` and the staging comparisons, with the staging area.
        "Git.Stage.Show.Staged" | "Git.Stage.Compare.Local.Staged" | "Git.Stage.Compare.Three.Versions" => {
            return vcs.staging && file && vcs.tracked;
        }
        "Git.ResolveConflicts" | "Git.RevertResolved" => return vcs.conflicted,
        // `GitCreateNewBranchAction`: not in a repository without commits.
        "Git.CreateNewBranch" => item.set_enabled(vcs.repository.has_commits),
        // `GitStash`: any repository.
        "Git.Stash" => item.set_enabled(true),
        // `VcsPushAction` and `CommonUpdateProjectAction`: any repository.
        "Vcs.Push" => item.set_enabled(true),
        "Vcs.UpdateProject" => present_update_project(item, context),
        // `GitPull` (`GitRepositoryAction.update`): any repository, its dialog chooses the remote.
        "Git.Pull" => item.set_enabled(true),
        // `GitMerge.update`: hidden while merging, enabled on a branch or a detached head.
        "Git.Merge" => {
            item.set_enabled(matches!(vcs.repository.state, RepositoryState::Normal | RepositoryState::Detached));
            return vcs.repository.state != RepositoryState::Merging;
        }
        // `GitBranchesAction`: any repository.
        "Git.Branches" => item.set_enabled(true),
        // `GitRebase`: hidden while rebasing, enabled on a branch or a detached head.
        "Git.Rebase" => {
            item.set_enabled(matches!(vcs.repository.state, RepositoryState::Normal | RepositoryState::Detached));
            return vcs.repository.state != RepositoryState::Rebasing;
        }
        // `GitTag` (`GitRepositoryAction`): any repository.
        "Git.Tag" => item.set_enabled(true),
        // `GitResetHead` (`GitRepositoryAction`): any repository.
        "Git.Reset" => item.set_enabled(true),
        // `GitConfigureRemotesAction`: a project with repositories.
        "Git.Configure.Remotes" => item.set_enabled(true),
        "Git.Clone" => item.set_enabled(true),
        "Git.Fetch" => {}
        // `GitUnstash.update`: disabled while the Stashes tab is hidden, which it is without
        // stashes (`GitStashUIHandler.isStashTabVisible`).
        "Git.Unstash" => item.set_enabled(vcs.repository.has_stashes),
        // `GitMergeCommitAction`: merging, with no conflicts left (else Resolve Conflicts shows).
        "Git.Merge.Commit" => {
            item.set_enabled(true);
            return vcs.repository.state == RepositoryState::Merging && !vcs.repository.has_conflicts;
        }
        // `GitAbortOperationAction`: enabled in its operation's state.
        "Git.Merge.Abort" => {
            item.set_enabled(true);
            return vcs.repository.state == RepositoryState::Merging;
        }
        "Git.MainMenu.RebaseActions" | "Git.Rebase.Abort" | "Git.Rebase.Continue" | "Git.Rebase.Skip" => {
            if vcs.repository.state != RepositoryState::Rebasing {
                return false;
            }
            item.set_enabled(true);
        }
        "Git.Revert.Abort" => {
            item.set_enabled(true);
            return vcs.repository.state == RepositoryState::Reverting;
        }
        "Git.CherryPick.Abort" => {
            item.set_enabled(true);
            return vcs.repository.state == RepositoryState::Grafting;
        }
        "Git.CherryPick.Continue" => return vcs.repository.state == RepositoryState::Grafting,
        _ => return false,
    }
    true
}

/// `AnnotateToggleAction`, a toggle: of a file that `has_history` in Git, whose name for it this is
/// (`GitAnnotationProvider.getCustomActionName`).
pub(crate) fn present_annotate(item: &mut MenuItem, has_history: bool, annotated: bool) -> bool {
    item.text = "Annotate with Git Blame".into();
    item.set_enabled(true);
    item.icon = if annotated { MenuIcon::Checked } else { MenuIcon::Unchecked };
    has_history
}

/// `IgnoreFileAction` for the ignore file whose path from the repository's root follows.
pub(crate) const IGNORE_FILE_ACTION: &str = "IgnoreFileAction ";

pub(crate) fn is_ignore_action(id: &str) -> bool {
    matches!(id, "CreateNewIgnoreFileAction" | "AddToGitExcludeAction") || id.starts_with(IGNORE_FILE_ACTION)
}

/// `GitIgnoreFileActionGroup` for files of which some are unversioned (or folders that aren't ignored): the
/// `.gitignore` files that cover them all (named from the project's folder), or else a new one in the
/// repository's root, and `.git/info/exclude` (`AddToGitExcludeAction`). One action shows as
/// itself (`isPerformGroup`), more as a submenu.
pub(crate) fn present_ignore_group(item: &mut MenuItem, paths: &[MachinePathBuf], root: &MachinePath, cx: &App) -> bool {
    // `findSuitableIgnoreFiles`: those in a file's folder or a folder above it, for every file.
    let suitable = |path: &MachinePath| {
        let mut found = Vec::new();
        let mut folder = path.parent();
        while let Some(dir) = folder.filter(|dir| dir.starts_with(root)) {
            if files::known(&dir.join(".gitignore"), cx) == Some(FileKind::File) {
                found.push(dir.join(".gitignore"));
            }
            folder = dir.parent();
        }
        found
    };
    // Files that none covers don't count.
    let mut covered = paths.iter().map(|path| suitable(path)).filter(|ignore_files| !ignore_files.is_empty());
    let mut ignore_files = covered.next().unwrap_or_default();
    for others in covered {
        ignore_files.retain(|file| others.contains(file));
    }
    let mut actions: Vec<MenuItem> = ignore_files
        .iter()
        .map(|path| path.strip_prefix(root).unwrap_or(path).display().to_string())
        .map(|path| MenuItem::new(format!("{IGNORE_FILE_ACTION}{path}"), path))
        .collect();
    // `createNewIgnoreFileAction`: none for the root itself (`getCommonIgnoreFileRoot`), nor when
    // the root has one.
    if actions.is_empty() && !paths.is_empty() && paths.iter().all(|path| path != root) && !files::exists(&root.join(".gitignore"), cx) {
        actions.push(MenuItem::new("CreateNewIgnoreFileAction", "Add to .gitignore"));
    }
    actions.push(MenuItem::new("AddToGitExcludeAction", ".git/info/exclude"));
    for action in &mut actions {
        action.set_enabled(true);
        action.icon = MenuIcon::Path(jolt_ui::icons::file_types::IGNORED.into());
    }
    match actions.len() {
        1 => {
            let action = actions.remove(0);
            *item = action;
        }
        _ => {
            item.text = "Add to .gitignore".into();
            item.set_enabled(true);
            item.icon = MenuIcon::Path(jolt_ui::icons::file_types::IGNORED.into());
            item.submenu = Some(actions.into_iter().map(MenuEntry::Item).collect());
        }
    }
    true
}

/// What is selected in the Commit tool window's changes tree (`ChangesListView.uiDataSnapshot`), by absolute paths.
#[derive(Clone, Debug, Default)]
pub(crate) struct ChangesSelection {
    /// Whether the changelist itself is selected (`CHANGE_LISTS`).
    pub changelist: bool,
    /// Whether the project has changes, selected or not.
    pub has_changes: bool,
    /// The changed files under the selected nodes (`CHANGES`), and the unversioned ones (`UNVERSIONED_FILE_PATHS_DATA_KEY`).
    pub changes: Vec<MachinePathBuf>,
    pub unversioned: Vec<MachinePathBuf>,
    /// Whether there are ignored ones among them (`IGNORED_FILE_PATHS_DATA_KEY`).
    pub has_ignored: bool,
    /// Those of them that are on disk (`VIRTUAL_FILE_ARRAY`).
    pub on_disk: Vec<MachinePathBuf>,
    /// The unversioned files selected themselves (`EXACTLY_SELECTED_FILES_DATA_KEY`: a change isn't mapped to its file).
    pub exact: Vec<MachinePathBuf>,
    /// The file on disk of the row that the keyboard moves from (`VIRTUAL_FILE`).
    pub lead: Option<Lead>,
}

#[derive(Clone, Debug)]
pub(crate) struct Lead {
    pub path: MachinePathBuf,
    /// Whether a commit has it: it is neither unversioned nor added.
    pub has_history: bool,
}

impl ChangesSelection {
    /// Every selected file.
    pub fn files(&self) -> Vec<MachinePathBuf> {
        self.changes.iter().chain(&self.unversioned).cloned().collect()
    }

    /// The files that the ignore actions take (`IgnoreFileAction`'s `getSelectedFiles`).
    pub fn to_ignore(&self) -> &[MachinePathBuf] {
        if self.exact.is_empty() { &self.on_disk } else { &self.exact }
    }
}

/// The changes tree's selection, and the file (or, for several, the project's folder) for the actions on files.
pub(crate) struct ChangesContext {
    pub selection: ChangesSelection,
    /// Whether the lead's editor shows its annotation.
    pub lead_annotated: bool,
    pub file: FileContext,
}

/// `ShowStandaloneDiffAction.commonUpdate`: comparisons open in editor tabs.
pub(crate) const STANDALONE_DIFF_TEXT: &str = "Show Diff in a New Tab";

/// `Diff.ShowDiff` and `Diff.ShowStandaloneDiff`, with which a changes browser's menu begins (`ChangesBrowserBase.createPopupMenuActions`):
/// the second only shows while there is something to compare (`ShowStandaloneDiff.isActive`).
pub(crate) fn diff_items(can_show_diff: bool, cx: &App) -> Vec<MenuEntry> {
    let item = |id: &'static str, text: &'static str| {
        let shortcut = jolt_ui::popup_menu::ActionShortcuts::text(id, cx);
        MenuEntry::Item(MenuItem {
            enabled: can_show_diff,
            shortcut,
            icon: action_icon("AllIcons.Actions.Diff"),
            ..MenuItem::new(id, text)
        })
    };
    let standalone = can_show_diff.then(|| item("Diff.ShowStandaloneDiff", STANDALONE_DIFF_TEXT));
    [item("Diff.ShowDiff", "Show Diff")].into_iter().chain(standalone).collect()
}

/// The changes tree's popup menu (`ChangesViewPopupMenu`).
pub(crate) fn changes_view_menu(context: &ChangesContext, cx: &App) -> Vec<MenuEntry> {
    let git_group = ActionGroups::entries_at("Git.ContextMenu", "ChangesViewPopup", cx);
    present(ActionGroups::entries_at("ChangesViewPopupMenu", "ChangesViewPopup", cx), &|item| {
        present_changes_view(item, context, &git_group, cx)
    })
}

fn present_changes_view(item: &mut MenuItem, context: &ChangesContext, git_group: &[MenuEntry], cx: &App) -> bool {
    let ChangesSelection { changelist, has_changes, changes, unversioned, has_ignored, on_disk, lead, .. } = &context.selection;
    let count = changes.len() + unversioned.len();
    let single = count == 1;
    let in_changelist = *changelist || !changes.is_empty();
    match item.id.as_ref() {
        // `AbstractCommitChangesAction`: the commit of the selected files.
        "CheckinFiles" => item.text = if single { "Commit File\u{2026}" } else { "Commit Files\u{2026}" }.into(),
        // `RollbackAction.hasReversibleFiles`.
        "ChangesView.Revert" => item.set_enabled(*has_changes),
        // `ChangesViewShowDiffActionProvider.canShowDiff`.
        "Diff.ShowDiff" => item.set_enabled(count > 0),
        "Diff.ShowStandaloneDiff" => {
            item.text = STANDALONE_DIFF_TEXT.into();
            item.set_enabled(count > 0);
        }
        // `MoveChangesToAnotherListAction`: "Files" with changelists selected.
        "ChangesView.Move" => {
            item.text = if *changelist { "Move Files to Another Changelist\u{2026}" } else { "Move to Another Changelist\u{2026}" }.into();
            return count > 0;
        }
        // `ChangesViewPopupJumpToSourceAction`, as `EditSource`.
        // A group node's files are the selection too (`VcsTreeModelData.mapToVirtualFile`).
        "ChangesView.EditSource" => {
            item.text = "Jump to Source".into();
            item.set_enabled(true);
            return !on_disk.is_empty();
        }
        "CopyReferencePopupGroup" => {
            item.submenu = None;
            item.set_enabled(true);
            return !on_disk.is_empty();
        }
        // `VirtualFileDeleteProvider`.
        "$Delete" => {
            item.text = "Delete\u{2026}".into();
            item.set_enabled(true);
            return !on_disk.is_empty();
        }
        // `ScheduleForAdditionWithIgnoredFilesConfirmationAction`: unversioned files, or changes, all of which `GitAdd` adds.
        "ChangesView.AddUnversioned" => {
            item.set_enabled(true);
            return count > 0;
        }
        "ChangesView.NewChangeList" | "ChangesView.Rename" => return in_changelist,
        "ChangesView.RemoveChangeList" => return *changelist,
        "ChangesView.Shelve" => {}
        // `AbstractCommitChangesAction.update`: there are changes to commit.
        CREATE_LOCAL_PATCH => item.set_enabled(!changes.is_empty()),
        COPY_AS_PATCH => item.set_enabled(count > 0),
        "ChangesView.Refresh" => item.set_enabled(true),
        // `LocalHistoryGroup`.
        "LocalHistory" | "LocalHistory.ShowHistory" | "LocalHistory.ShowProjectHistory" | "RecentChanges" | "LocalHistory.PutLabel" => {
            if lead.is_none() {
                return false;
            }
        }
        "Annotate" => return present_annotate(item, lead.as_ref().is_some_and(|lead| lead.has_history), context.lead_annotated),
        // `ScheduleForAdditionAction.getUnversionedFiles`.
        "Git.Ignore.File" => {
            let Some(vcs) = context.file.vcs.as_ref().filter(|_| !unversioned.is_empty()) else { return false };
            return present_ignore_group(item, context.selection.to_ignore(), &vcs.root, cx);
        }
        "Git.RemoveFromVcs" => {
            item.set_enabled(true);
            return unversioned.is_empty() && !has_ignored && !on_disk.is_empty();
        }
        "VcsFileGroupPopup" => {
            if on_disk.is_empty() || context.file.vcs.is_none() {
                return false;
            }
            item.text = "Git".into();
            item.submenu = Some(git_group.to_vec());
        }
        "Vcs.ShowTabbedFileHistory" if context.file.selection.is_empty() => item.set_enabled(false),
        _ => return present_git(item, &context.file, cx),
    }
    if item.submenu.is_some() {
        item.set_enabled(true);
    }
    true
}

/// What a right click in the staging area's tree selected: the kinds of its file nodes
/// (`GitStageDataKeys.GIT_FILE_STATUS_NODES`).
pub(crate) struct StageContext {
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
    /// The selected nodes' files that are on disk.
    pub on_disk: Vec<MachinePathBuf>,
    /// Just one file is selected, which a commit has.
    pub has_history: bool,
    pub repository: Option<crate::git::Repository>,
}

/// The staging area tree's popup menu (`Git.Stage.Tree.Menu`).
pub(crate) fn stage_menu(context: &StageContext, cx: &App) -> Vec<MenuEntry> {
    present(ActionGroups::entries("Git.Stage.Tree.Menu", cx), &|item| present_stage(item, context, cx))
}

fn present_stage(item: &mut MenuItem, context: &StageContext, cx: &App) -> bool {
    let tracked = context.staged || context.unstaged || context.conflicted;
    let any = tracked || context.untracked;
    let on_disk = !context.on_disk.is_empty();
    match item.id.as_ref() {
        // `GitStageConflictAction`s: unmerged files.
        "Git.Stage.Merge" => {
            item.text = "Merge\u{2026}".into();
            return context.conflicted;
        }
        "Git.Stage.AcceptTheirs" => {
            item.text = "Accept Theirs".into();
            return context.conflicted;
        }
        "Git.Stage.AcceptYours" => {
            item.text = "Accept Yours".into();
            return context.conflicted;
        }
        // `StagingAreaOperation`s, each for the files of its kinds.
        "Git.Stage.Add" => {
            item.text = "Stage".into();
            item.icon = action_icon("AllIcons.General.Add");
            item.set_enabled(true);
            return context.unstaged || context.untracked;
        }
        "Git.Stage.Add.No.Content" => {
            item.text = "Stage Without Content".into();
            return context.untracked;
        }
        "Git.Stage.Reset" => {
            item.text = "Unstage".into();
            item.icon = action_icon("AllIcons.General.Remove");
            item.set_enabled(true);
            return context.staged;
        }
        "Git.Stage.Stash.Files" => {
            item.text = "Stash Files".into();
            return any;
        }
        "Git.Stage.Revert" => {
            item.text = "Rollback".into();
            item.icon = action_icon("AllIcons.Actions.Rollback");
            item.set_enabled(true);
            return context.unstaged;
        }
        "$Delete" => {
            item.text = "Delete\u{2026}".into();
            item.set_enabled(true);
            return on_disk;
        }
        "Git.Ignore.File" => {
            let Some(repository) = context.repository.as_ref().filter(|_| context.untracked) else { return false };
            return present_ignore_group(item, &context.on_disk, repository.root(), cx);
        }
        id if is_ignore_action(id) => {}
        // `updateStageDiffAvailability`: files that are not ignored.
        "Diff.ShowDiff" => {
            item.set_enabled(any);
            return any;
        }
        "Git.Stage.ThreeSideDiff" => return any,
        "Diff.ShowStandaloneDiff" => {
            item.text = STANDALONE_DIFF_TEXT.into();
            item.set_enabled(any);
            return any;
        }
        "EditSource" => {
            item.set_enabled(true);
            return on_disk;
        }
        // `GitStageCreatePatchActionProvider`.
        CREATE_PATCH | COPY_AS_PATCH => {
            item.set_enabled(true);
            return context.staged || context.unstaged || context.untracked;
        }
        "Vcs.ShowTabbedFileHistory" => item.set_enabled(context.has_history),
        // `VIRTUAL_FILE`: the one of the selected files, if there is just one.
        "LocalHistory" | "LocalHistory.ShowHistory" | "LocalHistory.ShowProjectHistory" | "RecentChanges" | "LocalHistory.PutLabel" => {
            if context.on_disk.len() != 1 {
                return false;
            }
            if item.submenu.is_some() {
                item.set_enabled(true);
            }
        }
        _ => return false,
    }
    true
}

/// The Branches popup's actions (`GitDefaultBranchesPopupStep.topLevelItems`): its own group's
/// (`Git.Experimental.Branch.Popup.Actions`), then the branch list's (`Git.Branches.List`), each
/// presented for the repository, the actions Jolt hasn't ported disabled.
pub(crate) fn branches_popup_actions(context: &FileContext, cx: &App) -> (Vec<MenuEntry>, Vec<MenuEntry>) {
    let present_item = |item: &mut MenuItem| present_branches_popup(item, context, cx);
    (
        present(ActionGroups::entries("Git.Experimental.Branch.Popup.Actions", cx), &present_item),
        present(ActionGroups::entries("Git.Branches.List", cx), &present_item),
    )
}

/// One of Git's actions on a file in the main menu: whether it shows.
pub(crate) fn present_main_menu_file(item: &mut MenuItem, context: &FileContext, cx: &App) -> bool {
    present_git(item, context, cx)
}

/// The main menu's actions that the workbench runs, presented for the project's root (`update`
/// in the main menu): whether each shows, or none for an action the workbench doesn't run.
pub(crate) fn present_main_menu(item: &mut MenuItem, context: &FileContext, cx: &App) -> Option<bool> {
    let vcs = context.vcs.as_ref()?;
    Some(match item.id.as_ref() {
        // `GitBranchesAction`: any repository.
        "Git.Branches" => {
            item.set_enabled(true);
            true
        }
        // `VcsShowLogAction` and `RefreshAction`: a project with a repository.
        "Vcs.Show.Log" | "Vcs.Log.OpenAnotherTab" | "Vcs.Log.OpenAnotherTabInEditor" | "ChangesView.Refresh" => {
            item.set_enabled(true);
            true
        }
        // `CheckinActionUtil.updateCommonCommitAction`: not with the staging area.
        CREATE_LOCAL_PATCH => {
            item.set_enabled(!vcs.staging);
            !vcs.staging
        }
        // `GitCreateWorkingTreeAction`: `isFresh`.
        "Git.CreateNewWorkingTree" => {
            item.set_enabled(vcs.repository.has_commits);
            true
        }
        // `GitFetch`: with a remote.
        "Git.Fetch" => {
            item.set_enabled(vcs.repository.has_remotes);
            true
        }
        "Vcs.UpdateProject" | "CheckinProject" | "Git.Commit.Stage" | "GitCheckoutFromInputAction" => {
            present_branches_popup(item, context, cx)
        }
        "Git.Merge.Abort"
        | "Git.CherryPick.Abort"
        | "Git.Revert.Abort"
        | "Git.Rebase.Abort"
        | "Git.Merge.Commit"
        | "Git.CreateNewBranch"
        | "Git.Stash"
        | "Git.Unstash"
        | "Vcs.Push"
        | "Git.Pull"
        | "Git.Merge"
        | "Git.Tag"
        | "Git.Reset"
        | "Git.Configure.Remotes" => present_git(item, context, cx),
        "Git.Rebase" | "Git.Rebase.Continue" | "Git.Rebase.Skip" => present_git(item, context, cx),
        // The operations' other actions, and those on conflicts, show only when they apply, disabled until ported.
        "Git.CherryPick.Continue" | "Git.ResolveConflicts" => present_git(item, context, cx),
        _ => return None,
    })
}

/// `AbstractCommonUpdateAction.update`: enabled, its name followed by three full stops
/// (`actionName += "..."`, not `StringUtil.ELLIPSIS`) when the options dialog shows first.
fn present_update_project(item: &mut MenuItem, context: &FileContext) {
    item.set_enabled(true);
    if jolt_settings::vcs_configuration::shows_update_options(&context.path) {
        item.text = format!("{}...", item.text.trim_end_matches(['.', '\u{2026}'])).into();
    }
}

fn present_branches_popup(item: &mut MenuItem, context: &FileContext, cx: &App) -> bool {
    let Some(vcs) = &context.vcs else { return false };
    match item.id.as_ref() {
        "Vcs.UpdateProject" => present_update_project(item, context),
        // `CommonCheckinProjectAction`, or the staging area's commit (`GitStageCommitAction`).
        "CheckinProject" => {
            item.set_enabled(true);
            return !vcs.staging;
        }
        "Git.Commit.Stage" => {
            item.set_enabled(true);
            return vcs.staging;
        }
        // `GitCreateWorkingTreeAction`: its icon only in this popup.
        "Git.CreateNewWorkingTree" => {
            item.icon = action_icon("com.intellij.vcs.git.icons.GitIcons.Worktree");
            // `isFresh`.
            item.set_enabled(vcs.repository.has_commits);
        }
        // `GitCheckoutFromInputAction`.
        "GitCheckoutFromInputAction" => {
            item.text = "Checkout Tag or Revision\u{2026}".into();
            // `disableActionIfAnyRepositoryIsFresh`.
            item.set_enabled(vcs.repository.has_commits);
        }
        _ => return present_git(item, context, cx),
    }
    true
}

/// An icon an action sets in code (`StagingAreaOperation.icon`), by its `AllIcons` field.
pub(crate) fn action_icon(reference: &str) -> MenuIcon {
    jolt_icons::action_icon(reference).map_or(MenuIcon::None, |path| MenuIcon::Path(path.into()))
}

/// What is wrong with creating `input` in `directory`, if anything: `checkFileNameInput` for a file,
/// `CreateDirectoryOrPackageHandler.checkInput` for a directory. The input may be a path: its
/// parts go down (`..` up, `~` to the home folder at its start), and none of them may be a file
/// already, nor the last one a folder. An ignored name is an error for a file and a warning for
/// a directory.
pub(crate) fn check_new_name(input: &str, directory: &MachinePath, is_directory: bool, cx: &App) -> Option<InputMessage> {
    let error = |text: String| Some(InputMessage::Error(text.into()));
    let tokens: Vec<&str> = input.split(['/', '\\']).filter(|token| !token.is_empty()).collect();
    // `CreateFileAction.getFileName`: the part after the last separator.
    let file_name = input.rsplit(['/', '\\']).next().unwrap_or(input);
    let mut folder = Some(directory.to_path_buf());
    for (index, token) in tokens.iter().enumerate() {
        let last = index + 1 == tokens.len();
        if (*token == "." || *token == "..") && last {
            let kind = if is_directory { "directory" } else { "file" };
            return error(format!("'{token}' is an invalid {kind} name"));
        }
        if let Some(current) = folder.clone() {
            if index == 0 && *token == "~" {
                folder = std::env::var_os("HOME").map(MachinePathBuf::from);
                if folder.is_none() {
                    return error("User home directory not found".into());
                }
            } else if *token == ".." {
                folder = current.parent().map(MachinePath::to_path_buf);
                if folder.is_none() {
                    return error(format!("Invalid directory: '{}{}..'", current.display(), std::path::MAIN_SEPARATOR));
                }
            } else if *token != "." {
                let child = current.join(token);
                folder = match files::known(&child, cx) {
                    Some(FileKind::File) => return error(format!("A file with the name '{token}' already exists")),
                    Some(FileKind::Folder) if last => return error(format!("A directory with the name '{token}' already exists")),
                    Some(FileKind::Folder) => Some(child),
                    Some(FileKind::Missing) | None => None,
                };
            }
        }
        if !is_directory && jolt_worker::is_ignored(file_name) {
            return error(format!("Trying to create a directory with an ignored name ('{token}'); the result will not be visible"));
        }
    }
    // `checkForWarnings`.
    let ignored = tokens.iter().find(|token| is_directory && jolt_worker::is_ignored(token))?;
    Some(InputMessage::Warning(
        format!("Trying to create a directory with an ignored name ('{ignored}'); the result will not be visible").into(),
    ))
}

/// What a copy action of `CopyReferencePopup` copies for a file (`CopyPathProvider.getPathToElement`).
/// `line` is the caret's in the file's editor, from one, where that has the focus. Copying a source root's path or a code
/// reference needs what Jolt does not have (source roots, PSI).
/// The paths from a root have slashes on every system, as `VfsUtilCore.getRelativePath` gives them.
fn copy_reference(
    id: &str,
    path: &MachinePath,
    project_root: &MachinePath,
    repository_root: Option<&MachinePath>,
    line: Option<usize>,
) -> Option<String> {
    match id {
        // `CopyFileWithLineNumberPathProvider`, and `CopyReferenceAction` without a language's names: `FqnUtil.getVirtualFileFqn`
        // and the line.
        "CopyPathWithLineNumber" | "CopyReference" => {
            let relative = path.strip_prefix(project_root).unwrap_or(path);
            line.map(|line| format!("{}:{line}", system_independent(relative)))
        }
        "CopyAbsolutePath" => Some(path.display().to_string()),
        "CopyFileName" => path.file_name().map(|name| name.to_string_lossy().into_owned()),
        // `CopyContentRootPathProvider`: from the project's folder, its one content root.
        "CopyContentRootPath" => path.strip_prefix(project_root).ok().map(system_independent),
        "CopyPathFromRepositoryRootProvider" => path.strip_prefix(repository_root?).ok().map(system_independent),
        _ => None,
    }
}

/// The paste group's Paste action, whose shortcut and icon the group shows.
pub(crate) fn paste_action(item: &MenuItem) -> Option<MenuItem> {
    item.submenu.as_ref()?.iter().find_map(|entry| match entry {
        MenuEntry::Item(child) if child.id.as_ref() == "$Paste" => Some(child.clone()),
        _ => None,
    })
}

/// `CreatePatchAction`, for changes in the work tree.
pub(crate) const CREATE_LOCAL_PATCH: &str = "ChangesView.CreatePatch";
/// `CreatePatchFromChangesAction`'s two actions.
pub(crate) const CREATE_PATCH: &str = "ChangesView.CreatePatchFromChanges";
pub(crate) const COPY_AS_PATCH: &str = "ChangesView.CreatePatchToClipboard";

/// `RevealFileAction.getActionName`.
pub(crate) fn reveal_text() -> String {
    if cfg!(target_os = "macos") { "Reveal in Finder".to_owned() } else { format!("Show in {}", jolt_settings::file_manager_name()) }
}

/// `RevealFileAction.openFile`: the system's file manager, showing `path` selected where it can, or a root's contents.
pub(crate) fn reveal(path: &MachinePath, cx: &App) {
    let Some(path) = path.as_local() else { return };
    if path.parent().is_some() { cx.reveal_path(path) } else { cx.open_with_system(path) }
}

/// `OpenInAssociatedApplicationAction`: the application the system opens the file with.
pub(crate) fn open_in_associated_application(path: &MachinePath, cx: &App) {
    let Some(path) = path.as_local() else { return };
    cx.open_with_system(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_popup_limits_selection_actions_to_selected_text() {
        for id in ["$Cut", "$Copy", "CopyAsPlainText", "FindSelectionInPath", "$SearchWeb"] {
            assert!(!present_editor(&mut MenuItem::new(id, ""), false, false));
            assert!(present_editor(&mut MenuItem::new(id, ""), true, false));
        }
        for id in ["$Paste", "Copy.Paste.Special", "EditorPasteSimple", "CopyReference"] {
            let mut item = MenuItem::new(id, "");
            item.set_enabled(false);
            assert!(present_editor(&mut item, false, false) && item.enabled);
        }
    }

    #[test]
    fn plain_text_actions_are_available_and_column_mode_is_checked() {
        for id in [
            "ShowIntentionActions",
            "Generate",
            "EditorToggleColumnMode",
            "FindSelectionInPath",
            "$SearchWeb",
            "CompareClipboardWithSelection",
        ] {
            let mut item = MenuItem::new(id, "");
            item.set_enabled(false);
            assert!(present_editor(&mut item, true, true) && item.enabled, "{id}");
            if id == "EditorToggleColumnMode" {
                assert!(matches!(item.icon, MenuIcon::Checked));
            }
        }
    }

    fn message(input: &str, directory: &MachinePath, is_directory: bool, cx: &mut gpui::TestAppContext) -> Option<String> {
        cx.update(|cx| check_new_name(input, directory, is_directory, cx)).map(|message| match message {
            InputMessage::Error(text) => format!("error: {text}"),
            InputMessage::Warning(text) => format!("warning: {text}"),
        })
    }

    #[gpui::test]
    fn checks_new_names(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("jolt-new-name-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        let _files = crate::test_support::know(MachinePath::new(&dir), &["", "sub"], cx);
        assert_eq!(message("b.txt", MachinePath::new(&dir), false, cx), None);
        assert_eq!(message("sub/b.txt", MachinePath::new(&dir), false, cx), None);
        assert_eq!(
            message("a.txt", MachinePath::new(&dir), false, cx).as_deref(),
            Some("error: A file with the name 'a.txt' already exists")
        );
        assert_eq!(
            message("sub", MachinePath::new(&dir), false, cx).as_deref(),
            Some("error: A directory with the name 'sub' already exists")
        );
        assert_eq!(
            message("a.txt/c", MachinePath::new(&dir), true, cx).as_deref(),
            Some("error: A file with the name 'a.txt' already exists")
        );
        assert_eq!(message("sub/..", MachinePath::new(&dir), false, cx).as_deref(), Some("error: '..' is an invalid file name"));
        assert_eq!(message("sub/..", MachinePath::new(&dir), true, cx).as_deref(), Some("error: '..' is an invalid directory name"));
        assert_eq!(message("sub/new", MachinePath::new(&dir), true, cx), None);
        assert_eq!(message("", MachinePath::new(&dir), false, cx), None);
        let ignored = "Trying to create a directory with an ignored name ('.git'); the result will not be visible";
        assert_eq!(message(".git", MachinePath::new(&dir), false, cx), Some(format!("error: {ignored}")));
        assert_eq!(message(".git", MachinePath::new(&dir), true, cx), Some(format!("warning: {ignored}")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copies_a_files_paths() {
        let root = MachinePath::new("/work/demo");
        let path = root.join("src/main.rs");
        let copy = |id: &str, repository: Option<&MachinePath>| copy_reference(id, &path, root, repository, None);
        assert_eq!(copy("CopyAbsolutePath", None).map(MachinePathBuf::from), Some(MachinePathBuf::from("/work/demo/src/main.rs")));
        assert_eq!(copy("CopyFileName", None).as_deref(), Some("main.rs"));
        assert_eq!(copy("CopyContentRootPath", None).as_deref(), Some("src/main.rs"));
        assert_eq!(copy("CopyPathFromRepositoryRootProvider", Some(MachinePath::new("/work"))).as_deref(), Some("demo/src/main.rs"));
        // Outside an editor there is no line, without a repository no path from its root.
        assert_eq!(copy("CopyPathWithLineNumber", None), None);
        assert_eq!(copy_reference("CopyPathWithLineNumber", &path, root, None, Some(3)).as_deref(), Some("src/main.rs:3"));
        assert_eq!(copy("CopyPathFromRepositoryRootProvider", None), None);
    }
}

/// `CopyReferencePopup.DEFAULT_WIDTH`.
const COPY_POPUP_WIDTH: f32 = 500.;
/// LangBundle `popup.title.copy`.
const COPY_POPUP_TITLE: &str = "Copy";

/// `CopyReferencePopup`'s list: what each action would copy beside its name, in a popup 500 wide.
/// Several files' paths are copied one to a line (`getQualifiedName`). Without a file there is nothing to copy, which an ordinary
/// popup says.
pub(crate) fn show_copy_reference<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut jolt_ui::popup_menu::ContextMenu,
    files: &[MachinePathBuf],
    root: MachinePathBuf,
    line: Option<usize>,
    position: gpui::Point<gpui::Pixels>,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<V>,
) {
    if files.is_empty() {
        let title = crate::main_menu::message("messages.ActionsBundle", "group.CopyReferencePopupGroup.text", &[], cx);
        let (entries, style) = (jolt_ui::list_popup::empty_menu(), Default::default());
        let title = Some(title.into());
        return jolt_ui::popup_menu::ContextMenu::show_list_with(view, menu, title, entries, position, style, |_, _, _, _| {}, window, cx);
    }
    let files = files.to_vec();
    let roots = workers::ask(&root, |_| FindGitRoots { paths: workers::folders(&files) }, cx);
    let show = move |view: &mut V, roots: Option<Vec<Option<WorkerPath>>>, window: &mut Window, cx: &mut Context<V>| {
        let mut roots = roots.unwrap_or_default().into_iter();
        let machine = root.machine();
        let in_repository = |path| (path, roots.next().flatten().map(|root| machine.path(&root)));
        let files = files.into_iter().map(in_repository).collect();
        show_references(view, menu, files, &root, line, position, window, cx);
    };
    jolt_ui::popup_menu::ContextMenu::fill(view, menu, roots, position, show, window, cx);
}

/// `files` have the folder of the repository that each is in.
#[allow(clippy::too_many_arguments)]
fn show_references<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut jolt_ui::popup_menu::ContextMenu,
    files: Vec<(MachinePathBuf, Option<MachinePathBuf>)>,
    root: &MachinePath,
    line: Option<usize>,
    position: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    use jolt_ui::list_popup::{ListEntry, ListItem};
    let mut texts: std::collections::HashMap<gpui::SharedString, String> = Default::default();
    let entries = ActionGroups::entries("CopyReferencePopupGroup", cx)
        .into_iter()
        .filter_map(|entry| match entry {
            MenuEntry::Separator => Some(ListEntry::Separator),
            MenuEntry::Header(text) => Some(ListEntry::Header(text)),
            MenuEntry::Item(item) => {
                let paths: Vec<_> = files
                    .iter()
                    .filter_map(|(path, repository)| copy_reference(&item.id, path, root, repository.as_deref(), line))
                    .filter(|path| !path.trim().is_empty())
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                let text = paths.join("\n");
                texts.insert(item.id.clone(), text.clone());
                let row = copy_row(item.text.clone(), item.shortcut.clone(), text.into(), cx);
                Some(ListEntry::Item(ListItem { custom: Some(row), ..ListItem::new(item.id, item.text) }))
            }
        })
        .collect();
    jolt_ui::popup_menu::ContextMenu::show_list_with(
        view,
        menu,
        Some(COPY_POPUP_TITLE.into()),
        entries,
        position,
        copy_popup_style(),
        move |_, id, _, cx| {
            if let Some(text) = texts.get(&id) {
                jolt_ui::clipboard::write(text.clone(), cx);
            }
        },
        window,
        cx,
    );
}

/// `CopyReferencePopup` in an editor whose text is of no file.
pub(crate) fn show_nothing_to_copy<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut jolt_ui::popup_menu::ContextMenu,
    position: gpui::Point<gpui::Pixels>,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<V>,
) {
    let mut entries = jolt_ui::list_popup::empty_menu();
    for entry in &mut entries {
        if let jolt_ui::list_popup::ListEntry::Item(item) = entry {
            item.custom = Some(copy_row(item.text.clone(), None, Default::default(), cx));
        }
    }
    let (title, style) = (Some(COPY_POPUP_TITLE.into()), copy_popup_style());
    jolt_ui::popup_menu::ContextMenu::show_list_with(view, menu, title, entries, position, style, |_, _, _, _| {}, window, cx);
}

fn copy_popup_style() -> jolt_ui::list_popup::ListStyle {
    jolt_ui::list_popup::ListStyle { min_width: COPY_POPUP_WIDTH, ..jolt_ui::list_popup::ListStyle::actions() }
}

/// `CopyReferencePopup`'s renderer: a `GridBagLayout` of the action's name,
/// its shortcut and, at the right, what it copies, cut off where it doesn't fit.
fn copy_row(
    name: gpui::SharedString,
    shortcut: Option<gpui::SharedString>,
    copied: gpui::SharedString,
    cx: &App,
) -> jolt_ui::list_popup::CustomRow {
    use gpui::{IntoElement as _, ParentElement as _, Styled as _, px};
    use jolt_ui::ActiveTheme as _;
    /// `UIUtil.DEFAULT_HGAP`, before the shortcut and the copied text.
    const HGAP: f32 = 10.;
    /// The labels' `JBUI.Borders.empty(1)`.
    const BORDER: f32 = 1.;
    let height = f32::from(jolt_ui::current_theme::list::row_height(cx.theme()));
    let render = move |selected: bool, window: &mut gpui::Window, cx: &mut App| {
        let theme = cx.theme();
        let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
        let inset = f32::from(theme.px("Popup.Selection.leftRightInset", 8));
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        // `GridBagLayout` centers a cell as tall as the copied text's label, the tallest.
        let line = metrics.height + 2 * BORDER as i32;
        let top = metrics.top_for_baseline((height as i32 - line) / 2 + BORDER as i32 + metrics.ascent);
        let foreground = theme.color_or(if selected { "List.selectionForeground" } else { "List.foreground" }, 0xD1D3D9);
        // `NamedColorUtil.getInactiveTextColor`.
        let info = if selected { foreground } else { theme.color_or("Component.infoForeground", 0x787878) };
        let width_of = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, size, window));
        let label = |text: gpui::SharedString, x: f32, color: gpui::Hsla| {
            gpui::div().absolute().left(px(x)).top(top).line_height(metrics.line_height()).whitespace_nowrap().text_color(color).child(text)
        };
        // The icon label is empty: no action here has an icon, and `customizeComponent` takes its
        // border away without one.
        let name_x = inset + f32::from(inner.left);
        let shortcut_x = name_x + width_of(&name) + HGAP;
        let end = shortcut.as_ref().map_or(shortcut_x, |shortcut| shortcut_x + width_of(shortcut));
        let right = COPY_POPUP_WIDTH - inset - f32::from(inner.right) - BORDER;
        // A label paints a line break as nothing. One that fits sits at the right (`anchor(EAST)`);
        // one that doesn't gets the cell's width (`GridBagLayout`) and starts at its left.
        let copied = copied.replace('\n', "");
        let start = end + HGAP;
        let width = width_of(&copied);
        let copied_x = (right - width).max(start);
        let copied = jolt_ui::text_metrics::clip_string(&copied, right - start, &font, size, window);
        gpui::div()
            .relative()
            .size_full()
            .child(label(name.clone(), name_x, foreground))
            .children(shortcut.clone().map(|shortcut| label(shortcut, shortcut_x, info)))
            .child(label(copied.into(), copied_x, info))
            .into_any_element()
    };
    jolt_ui::list_popup::CustomRow { height, width: 0., selection: None, inset: None, background: None, render: std::rc::Rc::new(render) }
}
