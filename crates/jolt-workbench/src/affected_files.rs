// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/CommitChangesViewer.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/LoadingCommittedChangeListPanel.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/CommittedChangeListPanel.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/CommittedChangesBrowser.java

//! All files of a commit in the Changes tool window, with the commit's details under them.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, Task, Window, div,
    prelude::*,
};
use jolt_git::CommitHash;
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, MenuEntry, MenuItem};
use jolt_ui::{ActionButton, ActiveTheme as _, scrollbar};
use jolt_util::machine_path::MachinePathBuf;
use jolt_vcs_log::LogRefs;

use crate::change_diff::{ChangeRequest, short_hash};
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, OPEN_PREVIEW, TreeKind, browser_toolbar, under_toolbar};
use crate::changes_window::ChangesContentEvent;
use crate::commit_details_list::{CommitDetailsList, OpenCommit};
use crate::commit_files::{BROWSER_MENU, COPY_REVISION, CommitFiles, HISTORY, REVERT};
use crate::commit_view::PreviewChange;
use crate::context_menus::action_icon;
use crate::git::Repository;
use crate::loading_changes::LoadingChanges;
use crate::log_changes::{CommitChanges, LogChange};
use crate::log_layout;
use crate::log_view::commit_file_icon;
use crate::main_menu::log_message;
use crate::stage_tree::{self, Place};

/// A commit's files to show, and which of them to select.
#[derive(Clone)]
pub(crate) struct AffectedFilesOf {
    pub repository: Repository,
    pub commit: CommitHash,
    /// From the repository's root.
    pub file: Option<MachinePathBuf>,
}

impl AffectedFilesOf {
    pub fn title(&self, cx: &App) -> SharedString {
        log_message("dialog.title.paths.affected.by.commit", &[short_hash(&self.commit.to_string())], cx)
    }
}

pub(crate) struct AffectedFiles {
    of: AffectedFilesOf,
    project: MachinePathBuf,
    /// Those the commit changed itself.
    changes: CommitChanges,
    tree: Entity<ChangesTree>,
    details: Entity<CommitDetailsList>,
    loading: LoadingChanges,
    reading: Option<Task<()>>,
}

impl EventEmitter<ChangesContentEvent> for AffectedFiles {}

impl Focusable for AffectedFiles {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl AffectedFiles {
    pub fn tree(&self) -> &Entity<ChangesTree> {
        &self.tree
    }

    pub fn new(of: AffectedFilesOf, refs: &Arc<LogRefs>, project: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: project.clone(),
            icon: commit_file_icon,
            inclusion: None,
            actions: &["Diff.ShowDiff", OPEN_PREVIEW, "Diff.ShowStandaloneDiff", "EditSource", COPY_REVISION],
            opens: true,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&tree, |_, _, event: &ChangesTreeEvent, cx| {
            if let Some(event) = ChangesContentEvent::of_tree(event) {
                cx.emit(event);
            }
            cx.notify();
        })
        .detach();
        let details = cx.new(|cx| CommitDetailsList::new(project.clone(), cx));
        details.update(cx, |details, cx| details.show(vec![of.commit], 1, refs, &of.repository, &project, cx));
        cx.subscribe(&details, |_, _, OpenCommit(hash), cx| cx.emit(ChangesContentEvent::OpenCommit(hash.clone()))).detach();
        let mut this =
            Self { of, project, changes: CommitChanges::default(), tree, details, loading: LoadingChanges::new(cx), reading: None };
        this.read(cx);
        this
    }

    /// `loadChangesInBackground`.
    fn read(&mut self, cx: &mut Context<Self>) {
        let AffectedFilesOf { repository, commit, .. } = self.of.clone();
        let changes = cx.background_spawn(async move {
            let hash = commit.to_string();
            let parents = repository.commit_with(&hash).await?.map(|commit| commit.parents).unwrap_or_default();
            CommitChanges::read(&repository, &hash, &parents).await
        });
        self.loading.start(|this: &mut Self| &mut this.loading, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let changes = changes.await;
            this.update(cx, |this, cx| this.show(changes, cx)).ok();
        }));
    }

    fn show(&mut self, read: jolt_git::Result<CommitChanges>, cx: &mut Context<Self>) {
        self.reading = None;
        let error = read.as_ref().err().map(|error| SharedString::from(error.presentable()));
        self.loading.stop(error, cx);
        self.changes = CommitChanges { to_parents: Vec::new(), ..read.unwrap_or_default() };
        let changes: Vec<_> = self.changes.own.iter().map(LogChange::as_change).collect();
        // `ChangesTree.selectFile`.
        let selected: Vec<MachinePathBuf> =
            self.of.file.iter().filter(|file| changes.iter().any(|change| change.path == **file)).cloned().collect();
        let build = move |place: &Place, grouping| stage_tree::commit_changes(&changes, place, grouping);
        let place = Place::new(self.of.repository.root(), &self.project);
        self.tree.update(cx, |tree, cx| {
            tree.set_nodes_keeping_state(place, build, cx);
            if !selected.is_empty() {
                tree.select_files(&selected, cx);
            }
        });
        cx.notify();
    }

    pub fn files<'a>(&'a self, cx: &'a App) -> CommitFiles<'a> {
        CommitFiles {
            root: self.of.repository.root(),
            changes: &self.changes,
            tree: self.tree.read(cx),
            commit: Some(self.of.commit.to_string()),
        }
    }

    pub fn hash(&self) -> String {
        self.of.commit.to_string()
    }

    pub fn preview_change(&self, from_refresh: bool, cx: &App) -> PreviewChange {
        let (chain, index) = self.files(cx).chain(cx).unwrap_or_default();
        PreviewChange { chain, index, has_one_selected: self.tree.read(cx).selected_files(cx).len() == 1, from_refresh }
    }

    /// The comparison's tab went on to another file.
    pub fn select_shown(&mut self, request: &ChangeRequest, cx: &mut Context<Self>) {
        if let Some((_, path)) = self.files(cx).shown_by(request) {
            self.tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == path, cx));
        }
    }

    /// `MyChangesBrowser.createPopupMenuActions`.
    pub fn menu(&self, cx: &App) -> Vec<MenuEntry> {
        // The version control system is that of the selected files.
        let is_versioned = !self.tree.read(cx).selected_files(cx).is_empty();
        let mut entries = self.files(cx).menu(BROWSER_MENU, 0, is_versioned, cx);
        let mut copy = MenuItem::new(COPY_REVISION, ActionTexts::text(COPY_REVISION, None, cx).unwrap_or_default());
        copy.shortcut = ActionShortcuts::text(COPY_REVISION, cx);
        copy.icon = action_icon("AllIcons.Actions.Copy");
        copy.set_enabled(true);
        entries.push(MenuEntry::Item(copy));
        entries
    }
}

impl Render for AffectedFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files(cx);
        let is_versioned = !self.tree.read(cx).selected_files(cx).is_empty();
        let button = |name: &'static str, icon: &'static str, id: &'static str| {
            let view = cx.weak_entity();
            ActionButton::new(name, icon).action(id, None).disabled(!files.can_perform(id, cx)).on_click(move |_, _, cx| {
                view.update(cx, |_, cx| cx.emit(ChangesContentEvent::Perform(id.into()))).ok();
            })
        };
        let toolbar = ActionToolbar::new("affected-files-toolbar")
            .button(button("affected-diff", "expui/vcs/diff.svg", "Diff.ShowDiff"))
            .button(button("affected-revert", "expui/vcs/revert.svg", REVERT))
            .when(is_versioned, |toolbar| toolbar.button(button("affected-history", "expui/general/history.svg", HISTORY)))
            .separator();
        let toolbar = browser_toolbar(toolbar, &self.tree, None, cx);
        // `setShowSideBorders(false)` leaves a plain line over the files, whether scrolled or not.
        let browser = div().size_full().flex().flex_col().child(toolbar).child(under_toolbar(self.tree.clone(), true, cx.theme()));
        let least = action_toolbar::minimum_height(cx.theme()) + scrollbar::scroll_pane_minimum_size(0., false).1;
        let panel = log_layout::with_details("affected-files-splitter", browser, least, &self.details);
        self.loading.render(panel, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use jolt_util::machine_path::MachinePath;

    use super::*;
    use crate::commit_files::FilesRequest;
    use crate::test_support::{commit, load_groups, load_texts, repository};

    fn shown(of: AffectedFilesOf, cx: &mut TestAppContext) -> Entity<AffectedFiles> {
        let project = of.repository.root().to_path_buf();
        let view = cx.new(|cx| AffectedFiles::new(of, &Arc::default(), project, cx));
        cx.run_until_parked();
        view
    }

    fn paths(files: Vec<ChangeRequest>) -> Vec<String> {
        let path = |file: &ChangeRequest| {
            let path = file.path().expect("a path").strip_prefix(&file.root).expect("in the repository");
            path.to_string_lossy().replace('\\', "/")
        };
        files.iter().map(path).collect()
    }

    /// The entries that can be chosen, and those that can't in brackets.
    fn menu(view: &Entity<AffectedFiles>, cx: &TestAppContext) -> Vec<String> {
        let name = |entry: &MenuEntry| match entry {
            MenuEntry::Item(item) if item.enabled => Some(item.id.to_string()),
            MenuEntry::Item(item) => Some(format!("({})", item.id)),
            _ => None,
        };
        cx.read(|cx| view.read(cx).menu(cx).iter().filter_map(name).collect())
    }

    #[gpui::test]
    fn shows_a_commits_files_and_what_can_be_done_with_them(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
            load_groups(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n"), ("gone", "g\n"), ("old", "1\n2\n3\n4\n5\n6\n")]);
        let root = repository.root().to_path_buf();
        let at = crate::test_support::on_worker(&repository, cx);
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        std::fs::remove_file(root.join("gone")).unwrap();
        std::fs::create_dir(root.join("in")).unwrap();
        std::fs::rename(root.join("old"), root.join("in/new")).unwrap();
        commit(MachinePath::new(folder.path()), &[("a", "two\n")], "second");
        let _files = crate::test_support::know(MachinePath::new(&root), &["", "in"], cx);
        let hash = repository.head().unwrap();
        let last = CommitHash::parse(&hash).unwrap();
        let of = |file: Option<&str>| AffectedFilesOf { repository: at.clone(), commit: last, file: file.map(Into::into) };
        let request = |view: &Entity<AffectedFiles>, id: &str, cx: &TestAppContext| cx.read(|cx| view.read(cx).files(cx).request(id, cx));

        // Nothing is selected: what needs selected files can't be done, and all go into a patch.
        let view = shown(of(None), cx);
        cx.read(|cx| {
            let view = view.read(cx);
            assert_eq!(view.of.title(cx), format!("Paths Affected by Commit {}", short_hash(&hash)));
            assert_eq!(view.tree.read(cx).all_files().len(), 3);
            let change = view.preview_change(false, cx);
            assert_eq!((change.chain.len(), change.index, change.has_one_selected), (3, 0, false));
        });
        let chosen = menu(&view, cx);
        assert!(
            ["(Vcs.RevertSelectedChanges)", "ChangesView.CreatePatchFromChanges"].iter().all(|id| chosen.iter().any(|entry| entry == id))
        );
        assert!(!chosen.iter().any(|id| id.contains(HISTORY) || id.contains("Vcs.GetVersion") || id.starts_with("Git.")), "{chosen:?}");
        assert_eq!(chosen.last().map(String::as_str), Some(COPY_REVISION));
        let Some(FilesRequest::CreatePatch { changes, copies: false }) = request(&view, "ChangesView.CreatePatchFromChanges", cx) else {
            panic!("a patch")
        };
        assert_eq!(changes.len(), 3);
        assert!(request(&view, HISTORY, cx).is_none());

        // The history's file is selected.
        let view = shown(of(Some("in/new")), cx);
        assert_eq!(cx.read(|cx| paths(view.read(cx).files(cx).selected(cx))), ["in/new"]);
        assert!(menu(&view, cx).iter().any(|id| id == HISTORY));
        let Some(FilesRequest::ShowHistory(path, revision)) = request(&view, HISTORY, cx) else { panic!("a history") };
        assert_eq!((path, &revision), (root.join("in/new").into(), &hash));
        let Some(FilesRequest::Apply { changes, reverse: true }) = request(&view, REVERT, cx) else { panic!("reverting") };
        assert_eq!(paths(changes), ["in/new"]);
        let Some(FilesRequest::Edit(files)) = request(&view, "EditSource", cx) else { panic!("files to edit") };
        assert_eq!(files, [root.join("in/new")]);
        let on_disk = |view: &Entity<AffectedFiles>, cx: &TestAppContext| {
            cx.read(|cx| (view.read(cx).tree.read(cx).files_on_disk(cx), view.read(cx).tree.read(cx).lead_on_disk(cx)))
        };
        assert_eq!(on_disk(&view, cx), (vec![root.join("in/new").into()], Some(root.join("in/new").into())));

        // A deleted file has its history in the commit that deleted it, and no version to open there.
        let view = shown(of(Some("gone")), cx);
        assert_eq!(on_disk(&view, cx), (Vec::new(), None));
        let Some(FilesRequest::ShowHistory(path, revision)) = request(&view, HISTORY, cx) else { panic!("a history") };
        assert_eq!((path, &revision), (root.join("gone").into(), &hash));
        assert!(menu(&view, cx).iter().any(|id| id == "(Vcs.OpenRepositoryVersion)"));

        // The comparison went on to another file.
        let another = cx.read(|cx| {
            view.read(cx).files(cx).chain(cx).unwrap().0.into_iter().find(|file| file.path() == Some(MachinePath::new(&root.join("a"))))
        });
        view.update(cx, |view, cx| view.select_shown(&another.unwrap(), cx));
        assert_eq!(cx.read(|cx| paths(view.read(cx).files(cx).selected(cx))), ["a"]);
    }

    #[gpui::test]
    fn a_merge_shows_only_its_own_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let folder = tempfile::tempdir().unwrap();
        let (repository, hash, _) = crate::log_changes::tests::merge(MachinePath::new(folder.path()));
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(repository.root()));
        // A file that the merge took over from one side isn't among them.
        let of = AffectedFilesOf {
            repository: crate::test_support::on_worker(&repository, cx),
            commit: CommitHash::parse(&hash).unwrap(),
            file: Some("left".into()),
        };
        let view = shown(of, cx);
        cx.read(|cx| {
            let view = view.read(cx);
            assert_eq!(view.changes.own.len(), 5);
            assert!(view.changes.to_parents.is_empty() && view.files(cx).selected(cx).is_empty());
        });
    }

    #[gpui::test]
    fn what_cant_be_read_is_told(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (_folder, repository) = repository(&[("a", "one\n")]);
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(repository.root()));
        let gone = CommitHash::parse(&"0123456789".repeat(4)).unwrap();
        let view = shown(AffectedFilesOf { repository: crate::test_support::on_worker(&repository, cx), commit: gone, file: None }, cx);
        cx.read(|cx| assert!(view.read(cx).loading.error().is_some() && view.read(cx).changes.own.is_empty()));
    }
}
