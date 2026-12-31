// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/ChangeDiffRequestProducer.java
// - platform/diff-impl/src/com/intellij/diff/DiffRequestFactoryImpl.java
// - platform/diff-impl/src/com/intellij/diff/editor/DiffEditorTabTitleProvider.kt
// - plugins/git4idea/backend/src/index/GitStageDiffUtil.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/DiffActionExecutor.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/ShowDiffWithLocalAction.java

//! A change's two revisions, compared in an editor tab (`ChangeDiffRequestProducer`).

use gpui::App;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use jolt_editor::document::FileFormat;
use jolt_git::{ContentVersion, StatusRecord};
use jolt_ui::popup_menu::ActionTexts;

use crate::diff_viewer::ChangeList;
use crate::files;

/// Where one side of a change comes from (`ContentRevision`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Revision {
    /// A commit, by hash (`GitContentRevision`).
    Commit(String),
    /// The index (`GitIndexVirtualFile`).
    Staged,
    /// The file in the work tree (`CurrentContentRevision`).
    Local,
}

/// A change to compare (`Change`): each side's revision and absolute path, `None` where the file
/// doesn't exist.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ChangeRequest {
    pub root: MachinePathBuf,
    pub before: Option<(Revision, MachinePathBuf)>,
    pub after: Option<(Revision, MachinePathBuf)>,
    /// The staging area's titles (`GitStageDiffUtil`): Staged and Local rather than the base and
    /// current versions.
    pub staging: bool,
    /// The titles of a comparison that isn't a change's (`DiffActionExecutor`'s `SimpleDiffRequest`): it
    /// is in no chain of files, and its titles show no paths.
    pub titles: Option<[String; 2]>,
    /// Whether the commit includes the change, for the commit view's changes.
    pub included: Option<bool>,
    /// The group the change counts in for the files counter: the run of the chain's requests
    /// with the same group around the shown one.
    pub group: usize,
    /// Which of the lists of changes shown together it is in (`ChangeWrapper.tag`): a merge's own changes, or those to one of
    /// its parents, which may hold the same change.
    pub tag: usize,
    /// Whether it compares a commit's file with the one on the disk, which isn't a change in the change list.
    pub is_with_local: bool,
    /// Whether it compares a file of the Repositories tool window (`VcsVirtualFileContentRevision`), whose path is a
    /// `RemoteFilePath`: it is never equal to the local file's, so that both titles show theirs.
    pub is_of_browsed_file: bool,
}

/// The files counter's place and count for `chain[index]`: its position in the run of requests
/// sharing its group (`DiffFilesCounterState` of the group's `ListSelection`).
pub(crate) fn counter(chain: &[ChangeRequest], index: usize) -> (usize, usize) {
    let Some(group) = chain.get(index).map(|request| request.group) else { return (0, 0) };
    let start = chain[..index].iter().rposition(|request| request.group != group).map_or(0, |i| i + 1);
    let end = chain[index..].iter().position(|request| request.group != group).map_or(chain.len(), |i| index + i);
    (index - start, end - start)
}

impl ChangeRequest {
    /// Whether both are changes of the same file, of whichever commits, in the same list (`ChangeWrapper.equals`); in the staging
    /// area, also of the same kind.
    pub(crate) fn is_of_same_file(&self, other: &Self) -> bool {
        let side = |side: &Option<(Revision, MachinePathBuf)>| side.as_ref().map(|(at, path)| (std::mem::discriminant(at), path.clone()));
        (self.staging, self.tag) == (other.staging, other.tag)
            && side(&self.before) == side(&other.before)
            && side(&self.after) == side(&other.after)
    }

    /// Whether both compare the same revisions, whatever else they say (`ChangeDiffRequestProducer.equals`).
    pub(crate) fn is_same_change(&self, other: &Self) -> bool {
        (&self.before, &self.after, self.staging) == (&other.before, &other.after, other.staging)
    }

    /// Whether a comparison of one is a comparison of the other, but for what [`ClipboardDiff::set_place`] changes: they may count
    /// in different groups or be in different lists, and the commit may include only one of them.
    ///
    /// [`ClipboardDiff::set_place`]: crate::clipboard_diff::ClipboardDiff::set_place
    pub(crate) fn shows_the_same(&self, other: &Self) -> bool {
        let included = self.included.filter(|_| other.included.is_some()).or(other.included);
        *self == Self { group: self.group, tag: self.tag, included, ..other.clone() }
    }

    /// What taking the text of the left or the right side is called in the staging area (`GitStageDiffUtil`).
    pub(crate) fn accept_texts(&self, cx: &gpui::App) -> [Option<gpui::SharedString>; 2] {
        let text = |bundle, key| ActionTexts::message(bundle, key, &[], cx);
        match (&self.before, &self.after) {
            (Some((Revision::Staged, _)), Some((Revision::Local, _))) if self.staging => [
                text("messages.DiffBundle", "action.presentation.diff.revert.text"),
                text("messages.GitBundle", "action.label.add.unstaged.range"),
            ],
            (Some(_), Some((Revision::Staged, _))) if self.staging => [text("messages.GitBundle", "action.label.reset.staged.range"), None],
            _ => [None, None],
        }
    }

    /// The changed file (`ChangesUtil.getFilePath`): after the change, or before it when it is gone.
    pub(crate) fn path(&self) -> Option<&MachinePath> {
        self.after.as_ref().or(self.before.as_ref()).map(|(_, path)| path.as_path())
    }

    /// The changed file's name.
    pub(crate) fn file_name(&self) -> String {
        self.path().and_then(MachinePath::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The file in the work tree one of the sides shows.
    pub(crate) fn local_path(&self) -> Option<&MachinePath> {
        self.path_at(Revision::Local)
    }

    /// The file whose text in the index one of the sides shows.
    pub(crate) fn staged_path(&self) -> Option<&MachinePath> {
        self.path_at(Revision::Staged)
    }

    fn path_at(&self, revision: Revision) -> Option<&MachinePath> {
        let side = [&self.after, &self.before].into_iter().flatten().find(|(at, _)| *at == revision);
        side.map(|(_, path)| path.as_path())
    }

    /// The change back (`DvcsBranchUtil.swapRevisions`).
    pub(crate) fn swapped(self) -> Self {
        Self { before: self.after, after: self.before, ..self }
    }

    /// Each side's file in the work tree (`FileContextByPath`), if there is one at its path: Jump to Source opens it.
    pub(crate) fn source_paths(&self, cx: &App) -> [Option<MachinePathBuf>; 2] {
        [&self.before, &self.after].map(|side| side.as_ref().map(|(_, path)| path.clone()).filter(|path| files::is_file(path, cx)))
    }

    /// Each side's path as its title shows it (`DiffTitleWithDetailsCustomizers.getTitleCustomizers`):
    /// always the left's, the right's when it is another file or the left has none; relative to
    /// the repository's root, which stands for the project's directory
    /// (`DiffEditorTitleDetails.getRelativeOrFullPath`).
    pub(crate) fn title_paths(&self) -> [Option<String>; 2] {
        if self.titles.is_some() {
            return [None, None];
        }
        let display = |path: &MachinePath| path.strip_prefix(&self.root).unwrap_or(path).display().to_string();
        let before = self.before.as_ref().map(|(_, path)| display(path));
        let after = self
            .after
            .as_ref()
            .filter(|(_, path)| self.is_of_browsed_file || self.before.as_ref().is_none_or(|(_, before)| before != path))
            .map(|(_, path)| display(path));
        [before, after]
    }

    /// A change in the work tree against `HEAD` (`GitChangeProvider`'s changes): none before for
    /// an added file, none after for a deleted one.
    pub(crate) fn local(root: &MachinePath, change: &jolt_git::Change, head: Option<&str>) -> Self {
        let before = head
            .filter(|_| change.status != jolt_git::FileStatus::Added)
            .map(|head| (Revision::Commit(head.to_owned()), root.join(change.old_path.as_ref().unwrap_or(&change.path))));
        let after = (change.status != jolt_git::FileStatus::Deleted).then(|| (Revision::Local, root.join(&change.path)));
        Self { root: root.to_path_buf(), before, after, ..Self::default() }
    }

    /// An unversioned file (`UnversionedDiffRequestProducer`): nothing before it.
    pub(crate) fn unversioned(root: &MachinePath, path: &MachinePath) -> Self {
        Self { root: root.to_path_buf(), before: None, after: Some((Revision::Local, root.join(path))), ..Self::default() }
    }

    /// The staging area's staged (`compareHeadWithStaged`) or unstaged (`compareStagedWithLocal`) change of a file, with its
    /// revision in the last commit, if there is one.
    pub(crate) fn stage(root: &MachinePath, record: &StatusRecord, staged: bool, head: Option<&str>) -> Self {
        let side = |version, revision| record.has(version).then(|| (revision, root.join(record.path_in(version))));
        let (before, after) = if staged {
            let before = head.and_then(|head| side(ContentVersion::Head, Revision::Commit(head.to_owned())));
            (before, side(ContentVersion::Staged, Revision::Staged))
        } else {
            (side(ContentVersion::Staged, Revision::Staged), side(ContentVersion::Local, Revision::Local))
        };
        Self { root: root.to_path_buf(), before, after, staging: true, ..Self::default() }
    }

    /// A file against the last commit that changed it (`DiffActionExecutor.CompareToCurrentExecutor`,
    /// `GitDiffProvider.getCurrentRevision`): the full hash on the left and on the right VcsBundle
    /// `diff.title.local`, with the hash if the file isn't `changed` (`diff.title.local.with.number`).
    pub(crate) async fn same_version(repository: &crate::git::Repository, path: &MachinePath, changed: bool) -> Option<Self> {
        let root = repository.root();
        let committed = repository.last_commit_path(path).await;
        let revision = repository.last_revision(&committed).await?;
        let local = if changed { "Local".to_owned() } else { format!("Local ({revision})") };
        Some(Self {
            root: root.to_path_buf(),
            before: Some((Revision::Commit(revision.clone()), root.join(committed))),
            after: Some((Revision::Local, root.join(path))),
            titles: Some([revision, local]),
            ..Self::default()
        })
    }

    /// A committed change against the commit's first parent (`GitCommittedChangeList`).
    pub(crate) fn committed(root: &MachinePath, change: &jolt_git::Change, hash: &str, parent: Option<&str>) -> Self {
        let before = parent
            .filter(|_| change.status != jolt_git::FileStatus::Added)
            .map(|parent| (Revision::Commit(parent.to_owned()), root.join(change.old_path.as_ref().unwrap_or(&change.path))));
        let after = (change.status != jolt_git::FileStatus::Deleted).then(|| (Revision::Commit(hash.to_owned()), root.join(&change.path)));
        Self { root: root.to_path_buf(), before, after, ..Self::default() }
    }

    /// A change between two commits' files (`Change` with two `GitContentRevision`s), as the log's
    /// changes browser has them.
    pub(crate) fn revisions(root: &MachinePath, change: &crate::log_changes::LogChange) -> Self {
        Self::between(root, [change.before.as_ref(), change.after.as_ref()])
    }

    /// The same for its comparison (`MergedChangeDiffRequestProvider`).
    pub(crate) fn compared(root: &MachinePath, change: &crate::log_changes::LogChange) -> Self {
        Self::between(root, change.compared())
    }

    fn between(root: &MachinePath, sides: [Option<&crate::log_changes::Side>; 2]) -> Self {
        let [before, after] = sides.map(|side| side.map(|side| (Revision::Commit(side.hash.clone()), root.join(&side.path))));
        Self { root: root.to_path_buf(), before, after, ..Self::default() }
    }

    /// The change's file after it, or `before` it, against the one on the disk (`ShowDiffWithLocalAction.getChangeWithLocal`).
    pub(crate) fn with_local(self, before: bool, cx: &App) -> Option<Self> {
        let (revision, other) = if before { (self.before, self.after) } else { (self.after, self.before) };
        let local = [&revision, &other].into_iter().flatten().find(|(_, path)| files::is_file(path, cx));
        let local = local.map(|(_, path)| (Revision::Local, path.clone()));
        let is_empty = revision.is_none() && local.is_none();
        (!is_empty).then_some(Self { before: revision, after: local, is_with_local: true, ..self })
    }

    /// The file at `path` as a commit has it against the one on the disk, if there is one
    /// (`RepositoryBrowserPanel.createChangeVsLocal`).
    pub(crate) fn file_with_local(root: &MachinePath, hash: &str, path: &MachinePath, cx: &App) -> Self {
        Self {
            root: root.to_path_buf(),
            before: Some((Revision::Commit(hash.to_owned()), path.to_owned())),
            after: files::is_file(path, cx).then(|| (Revision::Local, path.to_owned())),
            is_with_local: true,
            is_of_browsed_file: true,
            ..Self::default()
        }
    }

    /// A commit's file, which `version` has after it, against `local` on the disk (`GitLogDiffHandler.showDiffWithLocal`).
    pub(crate) fn version_with_local(version: Self, local: &MachinePath) -> Self {
        let hash = match &version.after {
            Some((Revision::Commit(hash), _)) => hash.clone(),
            _ => String::new(),
        };
        Self {
            before: version.after,
            after: Some((Revision::Local, local.to_owned())),
            // GitBundle `git.log.diff.handler.local.version.content.title`.
            titles: Some([hash, "Local".to_owned()]),
            is_with_local: true,
            ..version
        }
    }

    /// `ChangeDiffRequestProducer.getRequestTitle`: `DiffRequestFactoryImpl.getTitleForModification`.
    pub(crate) fn title(&self) -> String {
        let [before, after] = [&self.before, &self.after].map(|side| side.as_ref().map(|(_, path)| path.as_path()));
        // `DiffActionExecutor`: the title of the file as it is now.
        let title = match (before, after) {
            // `GitStageDiffUtil.getTitle` gives the path a renamed file had as the one after.
            (Some(before), Some(after)) if self.staging && before != after => modification_title(Some(after), Some(before)),
            _ => modification_title(if self.titles.is_some() && !self.is_with_local { after } else { before }, after),
        };
        // VcsBundle `change.dialog.title.change.list.name`, of the default change list.
        if self.change_list() == ChangeList::None { title } else { format!("{title} [{}]", crate::stage_tree::Kind::Changes.text()) }
    }

    /// `ChangeDiffRequestProducer.createLocalChangeListRequest`: a file changed in the work tree, not one added or deleted.
    pub(crate) fn change_list(&self) -> ChangeList {
        if self.is_with_local || self.staging || self.titles.is_some() || self.before.is_none() || self.local_path().is_none() {
            return ChangeList::None;
        }
        self.included.map_or(ChangeList::Plain, ChangeList::Commit)
    }

    /// Each side's title: `getRevisionTitle` with the base and your version for a missing side,
    /// or the staging area's, whose preview (`in_preview`) doesn't tell the commit.
    pub(crate) fn side_titles(&self, in_preview: bool) -> [String; 2] {
        if let Some(titles) = &self.titles {
            return titles.clone();
        }
        let title = |side: &Option<(Revision, MachinePathBuf)>, default: &str| match side.as_ref().map(|(revision, _)| revision) {
            None => default.to_owned(),
            // `GitUtil.HEAD`.
            Some(Revision::Commit(_)) if self.staging && in_preview => "HEAD".to_owned(),
            // `VcsUtil.getShortRevisionString`: `DvcsUtil.getShortHash`.
            Some(Revision::Commit(hash)) => short_hash(hash).to_owned(),
            // GitBundle `stage.content.staged`.
            Some(Revision::Staged) => "Staged".to_owned(),
            // GitBundle `stage.content.local`, DiffBundle `merge.version.title.current`.
            Some(Revision::Local) => if self.staging { "Local" } else { "Current version" }.to_owned(),
        };
        // DiffBundle `merge.version.title.base` and `merge.version.title.our`.
        [title(&self.before, "Base version"), title(&self.after, "Your version")]
    }

    /// Reads each side's text with what it was written in, none for a missing side (`createContent`'s `createEmpty`), but for the
    /// revisions of which `known` has the text already.
    pub(crate) async fn load(
        &self,
        repository: &crate::git::Repository,
        known: impl Fn(&Revision) -> Option<String>,
    ) -> Result<[Option<(String, Option<FileFormat>)>; 2], String> {
        let read = async |side: &Option<(Revision, MachinePathBuf)>| -> Result<_, String> {
            let Some((revision, path)) = side else { return Ok(None) };
            if let Some(text) = known(revision) {
                return Ok(Some((text, None)));
            }
            let bytes = match revision {
                Revision::Commit(hash) => repository.file_content(hash, path).await.map_err(|e| e.0)?,
                Revision::Staged => repository.file_content("", path).await.map_err(|e| e.0)?,
                Revision::Local => repository.local_content(path).await?,
            };
            let document = crate::encodings::document_of_revision(repository, &bytes, path).await;
            Ok(Some((document.rope().to_string(), Some(document.format))))
        };
        let (before, after) = futures::future::join(read(&self.before), read(&self.after)).await;
        Ok([before?, after?])
    }
}

/// `VcsLogUtil.SHORT_HASH_LENGTH`.
pub(crate) const SHORT_HASH_LENGTH: usize = 8;

/// `VcsLogUtil.getShortHash`: the first characters.
pub(crate) fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(SHORT_HASH_LENGTH)]
}

/// `DiffRequestFactoryImpl.getTitle` with `DIFF_TITLE_RENAME_SEPARATOR`.
fn modification_title(before: Option<&MachinePath>, after: Option<&MachinePath>) -> String {
    let name =
        |path: &MachinePath| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    let parent = |path: &MachinePath| path.parent().map(|p| p.display().to_string());
    // `getContentTitle`: the name and its parent folder.
    let content = |path: &MachinePath| match parent(path) {
        Some(parent) => format!("{} ({parent})", name(path)),
        None => path.display().to_string(),
    };
    const SEPARATOR: &str = " -> ";
    match (before, after) {
        // DiffBundle `diff.files.dialog.title`.
        (None, None) => "Diff".to_owned(),
        (Some(path), None) | (None, Some(path)) => content(path),
        (Some(a), Some(b)) if a == b => content(a),
        (Some(a), Some(b)) => match (parent(a), parent(b)) {
            (Some(pa), Some(pb)) if pa == pb => format!("{}{SEPARATOR}{} ({pa})", name(a), name(b)),
            (Some(pa), Some(pb)) if name(a) == name(b) => format!("{} ({pa}{SEPARATOR}{pb})", name(a)),
            _ => format!("{}{SEPARATOR}{}", content(a), content(b)),
        },
    }
}

/// `DiffEditorTabTitleProvider.shorten`: titles of 30 characters or more are cut before their
/// parenthesis, or else shortened with an ellipsis.
pub(crate) fn tab_title(title: &str) -> String {
    const MAX_LENGTH: usize = 30;
    let length = title.chars().count();
    if length < MAX_LENGTH {
        return title.to_owned();
    }
    if let Some(index) = title.chars().position(|c| c == '(')
        && (1..MAX_LENGTH).contains(&index)
    {
        return title.chars().take(index).collect();
    }
    // `StringUtil.shortenTextWithEllipsis(text, 30, 0)`: the start, then the ellipsis.
    title.chars().take(MAX_LENGTH - 1).chain(std::iter::once('\u{2026}')).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_the_diff_request_factory() {
        let a = MachinePath::new("/p/src/a.rs");
        assert_eq!(modification_title(Some(a), Some(a)), "a.rs (/p/src)");
        assert_eq!(modification_title(Some(a), Some(MachinePath::new("/p/src/b.rs"))), "a.rs -> b.rs (/p/src)");
        assert_eq!(modification_title(Some(a), Some(MachinePath::new("/p/lib/a.rs"))), "a.rs (/p/src -> /p/lib)");
        assert_eq!(modification_title(None, Some(a)), "a.rs (/p/src)");
        assert_eq!(tab_title("a.rs (/p/src)"), "a.rs (/p/src)");
        assert_eq!(tab_title("main.rs (/Users/someone/Projects/x/src)"), "main.rs ");
        assert_eq!(short_hash("0123456789abcdef"), "01234567");
    }

    #[test]
    fn a_file_stays_the_same_change_after_a_commit() {
        let at = |hash: &str, name: &str| Some((Revision::Commit(hash.into()), MachinePathBuf::from(name)));
        let local = |name: &str| Some((Revision::Local, MachinePathBuf::from(name)));
        let change = |before, after| ChangeRequest { before, after, ..Default::default() };
        let (shown, committed) = (change(at("1", "a"), local("a")), change(at("2", "a"), local("a")));
        assert!(shown.is_of_same_file(&committed) && !shown.is_same_change(&committed));
        assert!(!shown.is_of_same_file(&change(at("1", "b"), local("a"))));
        let staged = Some((Revision::Staged, MachinePathBuf::from("a")));
        assert!(!change(at("1", "a"), staged.clone()).is_of_same_file(&change(staged, local("a"))));
    }

    #[gpui::test]
    fn a_change_compares_with_the_file_there_is_now(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| MachinePathBuf::from(folder.path().join(name));
        std::fs::write(folder.path().join("new.rs"), "now").unwrap();
        let _files = crate::test_support::know(MachinePath::new(folder.path()), &[""], cx);
        let commit = |hash: &str, name: &str| Some((Revision::Commit(hash.into()), file(name)));
        let change = |before, after| ChangeRequest { before, after, ..Default::default() };
        let local = Some((Revision::Local, file("new.rs")));
        let with_local = |request: ChangeRequest, before, cx: &mut gpui::TestAppContext| cx.update(|cx| request.with_local(before, cx));
        // A renamed file, from before it was renamed.
        let compared = with_local(change(commit("1", "old.rs"), commit("2", "new.rs")), true, cx).unwrap();
        assert_eq!((&compared.before, &compared.after), (&commit("1", "old.rs"), &local));
        assert_eq!(compared.change_list(), ChangeList::None);
        // One that was added, before it was there.
        let compared = with_local(change(None, commit("2", "new.rs")), true, cx).unwrap();
        assert_eq!((compared.before, compared.after), (None, local));
        // One that isn't there any more, after and before it was deleted.
        let deleted = change(commit("1", "gone.rs"), None);
        assert_eq!(with_local(deleted.clone(), false, cx), None);
        assert_eq!(with_local(deleted, true, cx).unwrap().after, None);
    }

    #[test]
    fn sides_are_titled_by_revision() {
        let change = jolt_git::Change { path: "a.rs".into(), status: jolt_git::FileStatus::Modified, old_path: None };
        let request = ChangeRequest::local(MachinePath::new("/p"), &change, Some("0123456789"));
        assert_eq!(request.side_titles(true), ["01234567", "Current version"]);
        let added = jolt_git::Change { status: jolt_git::FileStatus::Added, ..change };
        let request = ChangeRequest::local(MachinePath::new("/p"), &added, Some("0123456789"));
        assert_eq!(request.side_titles(true), ["Base version", "Current version"]);
        let record = StatusRecord { index: 'R', work_tree: 'M', path: "b.rs".into(), orig_path: Some("a.rs".into()) };
        let unstaged = ChangeRequest::stage(MachinePath::new("/p"), &record, false, None);
        assert_eq!((unstaged.side_titles(true), unstaged.title()), (["Staged".into(), "Local".into()], "b.rs (/p)".into()));
        let staged = ChangeRequest::stage(MachinePath::new("/p"), &record, true, Some("0123456789"));
        assert_eq!((staged.side_titles(true), staged.title()), (["HEAD".into(), "Staged".into()], "b.rs -> a.rs (/p)".into()));
        assert_eq!(staged.side_titles(false), ["01234567", "Staged"]);
        assert_eq!(staged.title_paths(), [Some("a.rs".into()), Some("b.rs".into())]);
    }
}
