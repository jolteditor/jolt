// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleReadOnlyAttributeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CloseProjectsActionBase.kt
// - platform/platform-impl/src/com/intellij/ide/actions/CloseProjectAction.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AddBomAction.java
// - platform/editor-ui-ex/src/com/intellij/codeStyle/AbstractConvertLineSeparatorsAction.java
// - platform/lang-impl/src/com/intellij/openapi/wm/impl/ProjectWindowActionGroup.kt

//! The main menu's actions on the current file and on projects.

use super::*;
use crate::bookmarks::{Bookmark, BookmarkContext, BookmarkState};
use crate::changes_tree::ChangesTree;
use crate::files;
use crate::layout_code::Step;
use crate::main_menu::{FileState, PROJECT_ACTION, separator_of};
use crate::project_files::Reader;
use jolt_editor::document::FileFormat;
use jolt_ui::notification_balloon::NotificationType;
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::tree::{Tree, TreeId};

/// The actions that run on the current file as they do from its popup menu.
const FILE_ACTIONS: [&str; 8] =
    ["RenameFile", "NewFile", "NewDir", "OpenInRightSplit", "Git.Add", "Annotate", "Compare.SameVersion", "ChangesView.Revert"];

/// Those of them that go by what git has of the file.
const NEED_GIT: [&str; 2] = ["Compare.SameVersion", "ChangesView.Revert"];

/// Whether what an action does goes by what git has of the file.
pub(super) fn needs_git(id: &str) -> bool {
    super::ignoring::is_action(id) || NEED_GIT.contains(&id)
}

/// The bookmarks of files selected in the Project view.
pub(super) fn bookmark_of(files: &[MachinePathBuf]) -> Option<BookmarkContext> {
    match files {
        [] => None,
        [file] => Some(BookmarkContext::One(Bookmark::File(file.clone()))),
        files => Some(BookmarkContext::Files(files.to_vec())),
    }
}

impl Workbench {
    /// The tree of changed files that has the focus.
    pub(super) fn focused_changes_tree(&self, window: &Window, cx: &App) -> Option<Entity<ChangesTree>> {
        let shown = self.changes_window.read(cx).shown(cx);
        let trees = [
            self.commit_view.read(cx).changes_tree().cloned(),
            Some(self.shown_log().read(cx).changes_tree().clone()),
            shown.map(|shown| shown.tree(cx).clone()),
        ];
        trees.into_iter().flatten().find(|tree| tree.focus_handle(cx).contains_focused(window, cx))
    }

    /// `SpeedSearchAction` in a tool window: opens the search of the tree that it shows.
    pub(super) fn speed_search_of(&self, tool: &str, cx: &App) -> Option<Box<dyn FnOnce(&mut Window, &mut App)>> {
        fn of<T: TreeId>(tree: &Entity<Tree<T>>) -> Option<Box<dyn FnOnce(&mut Window, &mut App)>> {
            let tree = tree.clone();
            Some(Box::new(move |window, cx| tree.update(cx, |tree, cx| tree.start_search("", window, cx))))
        }
        match tool {
            "Commit" => of(self.commit_view.read(cx).shown_tree().read(cx).tree()),
            VCS_TOOL_WINDOW if self.shown_console().is_some() => None,
            VCS_TOOL_WINDOW => match self.shown_history(cx) {
                Some(history) => {
                    let table = history.read(cx).table().clone();
                    Some(Box::new(move |window, cx| table.update(cx, |table, cx| table.start_search("", window, cx))))
                }
                None => of(self.shown_log().read(cx).changes_tree().read(cx).tree()),
            },
            layout::CHANGES => of(self.changes_window.read(cx).shown(cx)?.tree(cx).read(cx).tree()),
            layout::HIERARCHY => of(self.hierarchy_views.read(cx).contents().selected()?.view.read(cx).tree()),
            layout::REPOSITORIES => of(self.repository_browsers.read(cx).contents().selected()?.view.read(cx).tree()),
            _ => None,
        }
    }

    /// The files that actions act on (`VIRTUAL_FILE_ARRAY`), and whether they are the editor's: those selected in the
    /// Project view, the navigation bar, or the Commit, Structure, Bookmarks, Git or Changes tool window while it has the focus,
    /// else the selected editor's.
    fn current_files(&self, window: &Window, cx: &App) -> (Vec<MachinePathBuf>, bool) {
        if self.project_view.focus_handle(cx).contains_focused(window, cx) {
            return (self.project_view.read(cx).selection(cx), false);
        }
        if let Some(path) = self.nav_bar_selection(window, cx) {
            return (vec![path], false);
        }
        // The message is no file of the project.
        if self.commit_view.read(cx).is_message_focused(window, cx) {
            return (Vec::new(), false);
        }
        if self.commit_view.focus_handle(cx).contains_focused(window, cx) {
            return (self.commit_view.read(cx).selected_files(cx), false);
        }
        if self.structure_view.focus_handle(cx).contains_focused(window, cx) {
            return (self.structure_view.read(cx).path().map(MachinePath::to_path_buf).into_iter().collect(), false);
        }
        if self.bookmarks_view.focus_handle(cx).contains_focused(window, cx) {
            return (self.bookmarks_view.read(cx).selected_files(cx), false);
        }
        if self.is_active(VCS_TOOL_WINDOW, window, cx) {
            return (self.files_of_vcs_tab(window, cx), false);
        }
        if let Some(tree) = self.focused_changes_tree(window, cx) {
            return (tree.read(cx).files_on_disk(cx), false);
        }
        let in_tool_window = self.tool_windows.iter().any(|tool| tool.visible && self.is_active(tool.id, window, cx));
        let editor = self.editors.read(cx).active_path().filter(|_| !in_tool_window).map(|path| self.root.join(path));
        (editor.into_iter().collect(), !in_tool_window)
    }

    /// The file or folder of actions on a single one (`VIRTUAL_FILE`, `SelectInContext`): in a tree of changed files the selected
    /// row's, else the first of `paths`.
    fn current_file(&self, paths: &[MachinePathBuf], window: &Window, cx: &App) -> Option<MachinePathBuf> {
        match self.focused_changes_tree(window, cx) {
            Some(tree) => tree.read(cx).lead_on_disk(cx),
            None => paths.first().cloned(),
        }
    }

    /// What Reformat Code and Optimize Imports can do to files, so many of them folders, that aren't an editor's.
    pub(super) fn layout_actions(&self, paths: &[MachinePathBuf], folders: usize, cx: &App) -> Vec<Step> {
        let servers = self.language_servers.read(cx);
        let steps = [Step::Reformat, Step::OptimizeImports].into_iter();
        steps.filter(|step| crate::layout_code::is_available(*step, paths, folders, servers, cx)).collect()
    }

    /// What the actions on bookmarks show for files.
    pub(super) fn bookmark_state(&self, files: &[MachinePathBuf], cx: &App) -> BookmarkState {
        BookmarkState::new(bookmark_of(files), self.editors.read(cx).bookmarks().read(cx))
    }

    /// What the actions on bookmarks are on: the files selected in the Project view while it has the focus, else the line at
    /// the editor's caret (`contextBookmark`, `contextBookmarks`). The Bookmarks tool window has none.
    fn bookmark_context(&self, window: &Window, cx: &App) -> Option<BookmarkContext> {
        if self.bookmarks_view.focus_handle(cx).contains_focused(window, cx) {
            return None;
        }
        if !self.project_view.focus_handle(cx).contains_focused(window, cx) {
            return self.editors.read(cx).bookmark_context(cx);
        }
        bookmark_of(&self.project_view.read(cx).selection(cx))
    }

    /// What the main menu's actions on files see.
    pub(super) fn file_state(&self, window: &Window, cx: &App) -> FileState {
        let editors = self.editors.read(cx);
        let (paths, in_editor) = self.current_files(window, cx);
        let in_project_view = self.project_view.focus_handle(cx).contains_focused(window, cx);
        let editor = editors.active_path().map(|path| self.root.join(path));
        let is_read_only = |path: &&MachinePathBuf| editors.is_read_only(path).unwrap_or_else(|| files::is_read_only(path, cx));
        let single = match paths.as_slice() {
            [path] => Some(path),
            _ => None,
        };
        // Many files aren't asked about at each frame.
        let known = crate::main_menu::last_files(cx).filter(|last| paths.len() > 1 && last.paths == paths);
        let known = known.map(|last| (last.folders, last.read_only, last.can_copy, last.can_move));
        let (folders, read_only, can_copy, can_move) = known.unwrap_or_else(|| {
            let folders = if in_editor { 0 } else { paths.iter().filter(|path| files::is_folder(path, cx)).count() };
            let can_move = !paths.contains(&self.root) && super::can_move(&paths, |path| files::is_folder(path, cx));
            (folders, paths.iter().filter(is_read_only).count(), super::can_copy(&paths), can_move)
        });
        FileState {
            layout_actions: if in_editor { Vec::new() } else { self.layout_actions(&paths, folders, cx) },
            folders,
            read_only,
            can_copy,
            can_move,
            in_editor,
            has_operations: in_project_view || self.nav_bar_selection(window, cx).is_some(),
            format: single.and_then(|path| editors.format_of(path)),
            annotated: single.is_some_and(|path| editors.is_annotated(path, cx)),
            project_view_follows: in_project_view.then(|| self.project_view.read(cx).follows_editor()),
            bookmark: BookmarkState::new(self.bookmark_context(window, cx), editors.bookmarks().read(cx)),
            bookmark_targets: editors.bookmark_targets(cx),
            signs: editors.bookmarks().read(cx).bookmarks().assigned_signs(),
            can_paste: self.can_paste_files,
            editor,
            paths,
        }
    }

    /// Runs one of the main menu's actions on the current file or on projects; false for another.
    pub(super) fn perform_file_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(path) = id.strip_prefix(PROJECT_ACTION) {
            crate::reopen_project(MachinePathBuf::from(path), window.window_handle(), cx);
            return true;
        }
        if crate::bookmarks::is_action(id) {
            let (context, place) = (self.bookmark_context(window, cx), self.file_popup_place(window, cx));
            self.editors.update(cx, |editors, cx| editors.perform_on_bookmark(id, context, None, place, window, cx));
            return true;
        }
        let (paths, in_editor) = self.current_files(window, cx);
        if let Some(separator) = separator_of(id) {
            self.change_formats(paths, move |format| FileFormat { endings: separator, ..format }, window, cx);
            return true;
        }
        if Step::of(id).is_some() {
            return !in_editor && self.file_operation(id, &paths, window, cx);
        }
        match id {
            "ToggleReadOnlyAttribute" => {
                let toggled = |error: Option<String>, window: &mut Window, cx: &mut Context<EditorArea>| {
                    crate::main_menu::forget_files(cx);
                    if let Some(error) = error {
                        notify(window, Notification::new("System Messages", "Error", error, NotificationType::Error), cx);
                    }
                };
                self.editors.update(cx, |editors, cx| editors.toggle_read_only_files(paths, window, cx, toggled));
            }
            "AddBom" => self.change_formats(paths, |format| FileFormat { bom: format.bom || format.can_have_bom(), ..format }, window, cx),
            "RemoveBom" => {
                let files = self.files_under(paths, cx);
                workers::detach(workers::then_in(files, self, window, cx, |this, files, window, cx| {
                    this.editors.update(cx, |editors, cx| editors.remove_boms(files, window, cx));
                }));
            }
            select_in::ACTION | crate::file_path_popup::ACTION => {
                let Some(path) = self.current_file(&paths, window, cx) else { return false };
                let (context, place) = (FileContext::of(&path), self.file_popup_place(window, cx));
                self.show_file_popup(id, &context, place, window, cx);
            }
            SELECT_IN_PROJECT_VIEW => {
                if self.project_view.focus_handle(cx).contains_focused(window, cx) {
                    self.select_opened_file(window, cx);
                } else if let Some(path) = self.current_file(&paths, window, cx) {
                    self.select_in(select_in::PROJECT_VIEW, &path, window, cx);
                }
            }
            "CopyReferencePopupGroup" => {
                let editors = self.editors.read(cx);
                let editor = paths.first().filter(|_| in_editor).and_then(|path| editors.cached_editor(path));
                let line = editor.map(|editor| editor.read(cx).caret().line + 1);
                let position = self.file_popup_place(window, cx).position;
                let root = self.root.clone();
                context_menus::show_copy_reference(self, |this| &mut this.context_menu, &paths, root, line, position, window, cx);
            }
            "CloseAllUnmodifiedEditors" => self.editors.update(cx, |editors, cx| editors.close_unmodified(None, window, cx)),
            "CloseProject" => crate::close_projects(vec![self.root.clone()], cx),
            "CloseAllProjects" => crate::close_projects(crate::open_project_folders(cx), cx),
            "CloseOtherProjects" => {
                let others = crate::open_project_folders(cx).into_iter().filter(|other| *other != self.root).collect();
                crate::close_projects(others, cx);
            }
            "NextProjectWindow" | "PreviousProjectWindow" => {
                let next = crate::open_projects::project_beside(Some(&self.root), id == "NextProjectWindow", cx);
                let Some(next) = next else { return false };
                crate::reopen_project(next, window.window_handle(), cx);
            }
            "NewScratchFile" => self.new_scratch_file(paths.into_iter().next(), in_editor, window, cx),
            crate::scratches::NEW_BUFFER => self.editors.update(cx, |editors, cx| editors.new_scratch_buffer(window, cx)),
            crate::scratches::SHOW_FILES => {
                self.show_recent_locations(crate::recent_locations::Source::Scratches, false, window, cx);
            }
            crate::scratches::CHANGE_LANGUAGE => self.change_language(paths, window, cx),
            // `TabbedShowHistoryAction.getSelectedPaths`.
            "Vcs.ShowTabbedFileHistory" => {
                let editor = || self.editors.read(cx).active_path().map(|path| self.root.join(path));
                let paths = if paths.is_empty() { editor().into_iter().collect() } else { paths };
                if paths.is_empty() {
                    return false;
                }
                self.show_history(&paths, window, cx);
            }
            id if FILE_ACTIONS.contains(&id) => {
                let path = paths.into_iter().next().unwrap_or_else(|| self.root.clone());
                self.perform_with_info(id, path, Vec::new(), window, cx);
            }
            id if super::ignoring::is_action(id) => {
                let path = paths.first().cloned().unwrap_or_else(|| self.root.clone());
                self.perform_with_info(id, path, paths, window, cx);
            }
            _ => return false,
        }
        true
    }

    /// Performs an action on `path`, or on the selection that it is the first of. One that needs what git has of it has that read.
    pub(super) fn perform_with_info(
        &mut self,
        id: &str,
        path: MachinePathBuf,
        selection: Vec<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needs_git = needs_git(id);
        let id = id.to_owned();
        let perform = move |this: &mut Self, path: MachinePathBuf, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            let context = FileContext { selection, ..this.file_context(path, info, cx) };
            this.perform_on_file(&id, &context, window, cx);
        };
        if !needs_git {
            // At once, as the next keys may be for its dialog.
            let info = FileInfo::without_git(files::is_folder(&path, cx));
            return perform(self, path, info, window, cx);
        }
        let info = FileInfo::read(&path, None, cx);
        cx.spawn_in(window, async move |this, cx| {
            let info = info.await;
            this.update_in(cx, |this, window, cx| perform(this, path, info, window, cx)).ok();
        })
        .detach();
    }

    /// `AbstractConvertLineSeparatorsAction` and `AddBomAction`: the files, and those in the folders, with another format.
    /// Read-only and binary files, ignored folders and the project's own `.idea` stay as they are.
    fn change_formats(
        &mut self,
        paths: Vec<MachinePathBuf>,
        change: impl Fn(FileFormat) -> FileFormat + Send + Sync + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.files_under(paths, cx);
        workers::detach(workers::then_in(files, self, window, cx, move |this, files, window, cx| {
            this.editors.update(cx, |editors, cx| editors.change_formats(files, change, window, cx, |_, _, _, _| {}));
        }));
    }

    /// The files of `paths` and those in its folders, without what is ignored.
    fn files_under(&self, paths: Vec<MachinePathBuf>, cx: &mut App) -> impl Future<Output = Vec<MachinePathBuf>> + use<> {
        let settings = self.root.join(".idea");
        let reader = Reader::new(&self.root, cx);
        let (mut folders, mut files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| files::is_folder(path, cx));
        async move {
            while !folders.is_empty() {
                let entries = reader.read_all(std::mem::take(&mut folders)).await.into_iter().flat_map(|(_, entries)| entries);
                for entry in entries.filter(|entry| entry.path != settings) {
                    match (entry.is_folder, entry.is_link) {
                        (true, false) => folders.push(entry.path),
                        (true, true) => {}
                        (false, _) => files.push(entry.path),
                    }
                }
            }
            files
        }
    }
}
