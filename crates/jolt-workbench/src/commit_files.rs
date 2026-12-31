// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/CommittedChangesBrowser.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogChangesBrowser.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/TabbedShowHistoryForRevisionAction.java

//! What can be done with the files of a commit that a tree shows: their menu, and what its actions ask of the workbench.

use std::collections::{HashMap, HashSet};

use gpui::App;
use jolt_settings::LogOption;
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuIcon, present};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::{ChangeRequest, Revision};
use crate::changes_tree::ChangesTree;
use crate::context_menus::{COPY_AS_PATCH, CREATE_PATCH, diff_items};
use crate::files;
use crate::log_changes::{CommitChanges, LogChange};
use crate::stage_tree::Kind;

pub(crate) const REVERT: &str = "Vcs.RevertSelectedChanges";
pub(crate) const HISTORY: &str = "Vcs.ShowHistoryForRevision";
pub(crate) const COPY_REVISION: &str = "Vcs.CopyRevisionNumberAction";
/// The menu's group in the log, and in other browsers of a commit's files.
pub(crate) const LOG_MENU: &str = "Vcs.Log.ChangesBrowser.Popup";
pub(crate) const BROWSER_MENU: &str = "Vcs.RepositoryChangesBrowserMenu";

/// Something to do with a commit's files.
#[derive(Clone, Debug)]
pub enum FilesRequest {
    /// `ShowStandaloneDiffAction`: a tab of its own.
    StandaloneDiff(Vec<ChangeRequest>, usize),
    /// `OpenRepositoryVersionAction`: files as commits have them.
    OpenVersions(Vec<ChangeRequest>),
    /// `TabbedShowHistoryForRevisionAction`: the history of a file up to a commit.
    ShowHistory(MachinePathBuf, String),
    /// Files to edit.
    Edit(Vec<MachinePathBuf>),
    /// `CreatePatchFromChangesAction`: a patch of the changes, right into the clipboard or not.
    CreatePatch { changes: Vec<ChangeRequest>, copies: bool },
    /// `RevertCommittedStuffAbstractAction`: files' changes to make here too, or to take back.
    Apply { changes: Vec<ChangeRequest>, reverse: bool },
    /// `GetVersionAction`: the changes' files as the commit has them.
    GetVersions(Vec<ChangeRequest>),
}

/// The files that `tree` shows of one or more commits.
pub(crate) struct CommitFiles<'a> {
    /// The repository's root.
    pub root: &'a MachinePath,
    pub changes: &'a CommitChanges,
    pub tree: &'a ChangesTree,
    /// The commit, or the first of them.
    pub commit: Option<String>,
}

/// The number of the list that a change of `kind` is in ([`ChangeRequest::tag`]).
pub(crate) fn tag_of(kind: Kind) -> usize {
    match kind {
        Kind::ToParent(parent) => parent + 1,
        _ => 0,
    }
}

/// The files of changes that are there now (`ChangesUtil.iterateFiles`).
pub(crate) fn existing_files(changes: Vec<ChangeRequest>, cx: &App) -> Vec<MachinePathBuf> {
    let mut found = Vec::new();
    for (_, path) in changes.into_iter().flat_map(|change| [change.before, change.after]).flatten() {
        if files::is_file(&path, cx) && !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

impl<'a> CommitFiles<'a> {
    /// The changes, each with the kind of its node.
    fn by_kind(&self) -> impl Iterator<Item = (Kind, &'a LogChange)> + use<'a> {
        self.changes.all().map(|(parent, change)| (parent.map_or(Kind::Committed, Kind::ToParent), change))
    }

    /// The changes that a comparison goes through, each with its node's kind, and the place of the one it starts at: several
    /// selected ones, or all from the selected one on. Without `everywhere` those to a merge's parents are only among them when one
    /// of them is selected (`VcsTreeModelData.getListSelectionOrAll`).
    fn listed(&self, everywhere: bool, cx: &App) -> (Vec<(Kind, &'a LogChange)>, usize) {
        let (files, index) = self.tree.selection_or_all(cx);
        let selected = self.tree.selected_files(cx);
        let all = everywhere || selected.len() > 1 || selected.first().is_some_and(|file| !file.kind.expands_by_default());
        let changes: HashMap<(Kind, MachinePathBuf), &LogChange> =
            self.by_kind().map(|(kind, change)| ((kind, change.as_change().path.into()), change)).collect();
        let files = files.into_iter().filter(|file| all || file.kind.expands_by_default());
        (files.filter_map(|file| Some((file.kind, *changes.get(&(file.kind, file.path.clone()))?))).collect(), index)
    }

    /// The chain of a comparison in a tab of its own (`ChangesBrowserBase.showDiff`).
    pub fn chain(&self, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let (changes, index) = self.listed(false, cx);
        let chain: Vec<_> = changes.into_iter().map(|(_, change)| ChangeRequest::compared(self.root, change)).collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// The chain of the diff preview (`VcsLogDiffPreviewHandler`), which goes through a merge's own changes and those to its
    /// parents.
    pub fn preview_chain(&self, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let (changes, index) = self.listed(true, cx);
        let request =
            |(kind, change): (Kind, &LogChange)| ChangeRequest { tag: tag_of(kind), ..ChangeRequest::compared(self.root, change) };
        let chain: Vec<_> = changes.into_iter().map(request).collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// The file whose change is `request`, with the kind of its node.
    pub fn shown_by(&self, request: &ChangeRequest) -> Option<(Kind, MachinePathBuf)> {
        let is_shown = |(kind, change): &(Kind, &LogChange)| {
            tag_of(*kind) == request.tag && ChangeRequest::compared(self.root, change).is_same_change(request)
        };
        self.by_kind().find(is_shown).map(|(kind, change)| (kind, change.as_change().path.into()))
    }

    /// The selected changes.
    pub fn selected(&self, cx: &App) -> Vec<ChangeRequest> {
        let selected: HashSet<_> = self.tree.selected_files(cx).into_iter().map(|file| (file.kind, file.path.clone())).collect();
        let changes = self.by_kind().filter(|(kind, change)| selected.contains(&(*kind, change.as_change().path.into())));
        changes.map(|(_, change)| ChangeRequest::revisions(self.root, change)).collect()
    }

    /// The changes to make a patch of (`VcsDataKeys.CHANGES`): the selected ones, or all. Each file is among them once, where
    /// IntelliJ lists it again for each of a merge's parents.
    fn for_patch(&self, cx: &App) -> Vec<ChangeRequest> {
        let selected = self.selected(cx);
        if !selected.is_empty() {
            return selected;
        }
        let mut files = HashSet::new();
        let changes = self.changes.all().filter(|(_, change)| files.insert(change.as_change().path));
        changes.map(|(_, change)| ChangeRequest::revisions(self.root, change)).collect()
    }

    /// Those that leave a file (`OpenRepositoryVersionAction.hasValidChanges`).
    fn versions(&self, cx: &App) -> Vec<ChangeRequest> {
        self.selected(cx).into_iter().filter(|request| request.after.is_some()).collect()
    }

    /// The file and the commit whose history `TabbedShowHistoryForRevisionAction` shows (`getFileAndRevision`): those of the one
    /// selected change; of a deleted file, where it was, in the commit.
    fn file_and_revision(&self, cx: &App) -> Option<(MachinePathBuf, String)> {
        let [change] = <[_; 1]>::try_from(self.selected(cx)).ok()?;
        let of = |(revision, path)| match revision {
            Revision::Commit(hash) => Some((path, hash)),
            _ => None,
        };
        match change.after {
            Some(after) => of(after),
            None => {
                let (path, before) = of(change.before?)?;
                Some((path, self.commit.clone().unwrap_or(before)))
            }
        }
    }

    /// The selected changes' files that are there now.
    pub fn to_edit(&self, cx: &App) -> Vec<MachinePathBuf> {
        existing_files(self.selected(cx), cx)
    }

    /// The chain of `ShowDiffWithLocalAction`, or `ShowDiffBeforeWithLocalAction` (`before`).
    fn chain_with_local(&self, before: bool, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let (changes, index) = self.listed(false, cx);
        let compared: Vec<_> =
            changes.into_iter().map(|(_, change)| ChangeRequest::revisions(self.root, change).with_local(before, cx)).collect();
        // `ListSelection.map`.
        let index = compared[..index].iter().flatten().count();
        let chain: Vec<_> = compared.into_iter().flatten().collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// Whether Show Diff has something to show (`ChangesBrowserBase.canShowDiff`).
    pub fn can_show_diff(&self, cx: &App) -> bool {
        !self.listed(false, cx).0.is_empty()
    }

    /// Whether an action can run.
    pub fn can_perform(&self, id: &str, cx: &App) -> bool {
        match id {
            "Diff.ShowDiff" => self.can_show_diff(cx),
            "Vcs.OpenRepositoryVersion" => !self.versions(cx).is_empty(),
            "Vcs.EditSource" => !self.to_edit(cx).is_empty(),
            HISTORY => self.file_and_revision(cx).is_some(),
            "Vcs.ShowDiffWithLocal" => self.chain_with_local(false, cx).is_some(),
            "Vcs.ShowDiffWithLocal.Before" => self.chain_with_local(true, cx).is_some(),
            CREATE_PATCH | COPY_AS_PATCH => self.changes.all().next().is_some(),
            REVERT | "Vcs.ApplySelectedChanges" | "Vcs.GetVersion" => !self.selected(cx).is_empty(),
            _ => false,
        }
    }

    /// What an action asks for, of those that the workbench does.
    pub fn request(&self, id: &str, cx: &App) -> Option<FilesRequest> {
        let standalone = |(chain, index)| FilesRequest::StandaloneDiff(chain, index);
        Some(match id {
            "Diff.ShowStandaloneDiff" => return self.chain(cx).map(standalone),
            "Vcs.ShowDiffWithLocal" => return self.chain_with_local(false, cx).map(standalone),
            "Vcs.ShowDiffWithLocal.Before" => return self.chain_with_local(true, cx).map(standalone),
            "Vcs.EditSource" | "EditSource" => FilesRequest::Edit(self.to_edit(cx)),
            CREATE_PATCH | COPY_AS_PATCH => FilesRequest::CreatePatch { changes: self.for_patch(cx), copies: id == COPY_AS_PATCH },
            "Vcs.OpenRepositoryVersion" => FilesRequest::OpenVersions(self.versions(cx)),
            REVERT | "Vcs.ApplySelectedChanges" => FilesRequest::Apply { changes: self.selected(cx), reverse: id == REVERT },
            "Vcs.GetVersion" => FilesRequest::GetVersions(self.selected(cx)),
            HISTORY => return self.file_and_revision(cx).map(|(path, hash)| FilesRequest::ShowHistory(path, hash)),
            _ => return None,
        })
    }

    /// The menu (`createPopupMenuActions`): the comparisons and the entries of `group`. `is_versioned` tells whether it is known which
    /// version control system the files have (`VcsDataKeys.VCS`), and `commits` how many commits the log has selected.
    pub fn menu(&self, group: &'static str, commits: usize, is_versioned: bool, cx: &App) -> Vec<MenuEntry> {
        let mut entries = diff_items(self.can_show_diff(cx), cx);
        entries.extend(present(ActionGroups::entries_at(group, group, cx), &|item| match item.id.as_ref() {
            // `ShowChangesFromParentsAction`.
            id if id == LogOption::ChangesToParents.action() => {
                item.icon = if LogOption::ChangesToParents.is_on(cx) { MenuIcon::Checked } else { MenuIcon::Unchecked };
                item.set_enabled(true);
                true
            }
            // `OpenRepositoryVersionAction`'s text (VcsBundle `open.repository.version.text`).
            "Vcs.OpenRepositoryVersion" => {
                item.text = "Open Repository Version".into();
                item.set_enabled(self.can_perform(&item.id, cx));
                true
            }
            "Vcs.ShowDiffWithLocal"
            | "Vcs.ShowDiffWithLocal.Before"
            | REVERT
            | "Vcs.ApplySelectedChanges"
            | CREATE_PATCH
            | COPY_AS_PATCH => {
                item.set_enabled(self.can_perform(&item.id, cx));
                true
            }
            "Vcs.EditSource" => {
                item.set_enabled(self.can_perform(&item.id, cx));
                item.enabled
            }
            // `GetVersionFromRepositoryActionProvider`.
            "Vcs.GetVersion" => {
                item.text = "Get from Revision".into();
                item.set_enabled(self.can_perform(&item.id, cx));
                item.enabled
            }
            // `GitSingleCommitEditingAction`s.
            "Git.InMemory.Extract.Selected.Changes" | "Git.Drop.Selected.Changes" => commits == 1,
            // `TabbedShowHistoryForRevisionAction.isVisible`.
            HISTORY => {
                item.set_enabled(self.can_perform(&item.id, cx));
                is_versioned
            }
            _ => true,
        }));
        entries
    }
}
