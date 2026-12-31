// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/CommittedChangesTreeBrowser.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUtil.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsChangesLazilyParsedDetails.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsStatusMerger.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/MergedChange.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/MergedChangeDiffRequestProvider.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogAsyncChangesTreeModel.kt

//! The changes the log's changes browser shows for its selected commits: one commit's, of a merge also those to each of its
//! parents, or several commits' merged into one change per file (`VcsLogUtil.collectChanges`,
//! `CommittedChangesTreeBrowser.zipChanges`).

use crate::git::{Repository, plain};
use jolt_git::{Change, FileStatus};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

/// A side of a change: the commit and the file's path in it (`ContentRevision`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub hash: String,
    pub path: MachinePathBuf,
}

/// A change between two revisions (`Change`): none before for an added file, none after for a
/// deleted one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogChange {
    pub before: Option<Side>,
    pub after: Option<Side>,
    /// Of a file that a merge changed itself (`MergedChange.getSourceChanges`), the changes to each parent, the first of which
    /// this one is.
    pub to_parents: Vec<LogChange>,
}

/// The files of a commit (`VcsFullCommitDetails`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CommitChanges {
    /// Those it changed itself (`getChanges()`): of a merge those that differ from all of its parents.
    pub own: Vec<LogChange>,
    /// Of a merge, those that differ from each parent (`getChanges(int)`).
    pub to_parents: Vec<ChangesToParent>,
}

/// What a merge changed as against one of its parents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChangesToParent {
    pub hash: String,
    pub subject: String,
    pub changes: Vec<LogChange>,
}

impl CommitChanges {
    pub(crate) async fn read(repository: &Repository, hash: &str, parents: &[String]) -> jolt_git::Result<Self> {
        let to_parents = repository.changes_to_parents(hash, parents).await?;
        let committed = |change: &Change, parent: usize| LogChange::committed(change, hash, parents.get(parent).map(String::as_str));
        if parents.len() < 2 {
            let own = to_parents.first().into_iter().flatten().map(|change| committed(change, 0)).collect();
            return Ok(Self { own, to_parents: Vec::new() });
        }
        let own = jolt_git::own_changes(&to_parents).into_iter().filter_map(|changes| {
            let to_parents: Vec<_> = changes.iter().enumerate().map(|(parent, change)| committed(change, parent)).collect();
            let first = to_parents.first()?.clone();
            Some(LogChange { to_parents, ..first })
        });
        let subjects = repository.subjects(parents).await?;
        let of_parent = |(parent, (changes, subject)): (usize, (&Vec<Change>, String))| ChangesToParent {
            hash: parents[parent].clone(),
            subject,
            changes: changes.iter().map(|change| committed(change, parent)).collect(),
        };
        Ok(Self { own: own.collect(), to_parents: to_parents.iter().zip(subjects).enumerate().map(of_parent).collect() })
    }

    /// How many it lists (`VcsLogUtil.getSize`).
    pub(crate) fn size(&self) -> usize {
        if self.to_parents.is_empty() { self.own.len() } else { self.to_parents.iter().map(|parent| parent.changes.len()).sum() }
    }

    /// Those of files at `paths`, or below them (`collectAffectedChanges`). The paths are those of the Paths filter.
    pub(crate) fn affecting(self, paths: &[String]) -> Self {
        let affected = |changes: Vec<LogChange>| changes.into_iter().filter(|change| change.affects(paths)).collect();
        let to_parents = self.to_parents.into_iter().map(|parent| ChangesToParent { changes: affected(parent.changes), ..parent });
        Self { own: affected(self.own), to_parents: to_parents.collect() }
    }

    /// Each change with the place of the parent it is to, none for the commit's own.
    pub(crate) fn all(&self) -> impl Iterator<Item = (Option<usize>, &LogChange)> {
        let to_parents =
            self.to_parents.iter().enumerate().flat_map(|(at, parent)| parent.changes.iter().map(move |change| (Some(at), change)));
        self.own.iter().map(|change| (None, change)).chain(to_parents)
    }
}

impl LogChange {
    pub(crate) fn new(before: Option<Side>, after: Option<Side>) -> Self {
        Self { before, after, to_parents: Vec::new() }
    }

    /// A commit's change as git lists it, against the commit's first parent
    /// (`GitCommittedChangeList`).
    pub(crate) fn committed(change: &Change, hash: &str, parent: Option<&str>) -> Self {
        let before = parent
            .filter(|_| change.status != FileStatus::Added)
            .map(|parent| Side { hash: parent.to_owned(), path: change.old_path.clone().unwrap_or_else(|| change.path.clone()).into() });
        let after = (change.status != FileStatus::Deleted).then(|| Side { hash: hash.to_owned(), path: change.path.clone().into() });
        Self::new(before, after)
    }

    /// The change as the changes tree shows it: the file's path after (before, once deleted), its
    /// status from the sides it has, and the path it had when it moved. Of a merge's own change, what those to its parents have in
    /// common (`VcsStatusMerger.merge`).
    pub(crate) fn as_change(&self) -> Change {
        if let Some((first, others)) = self.to_parents.split_first() {
            let first = first.as_change();
            let others: Vec<Change> = others.iter().map(Self::as_change).collect();
            // `Change.Type`: a moved file is one of its own.
            let is_like_first = |other: &Change| other.status == first.status && other.old_path == first.old_path;
            if others.iter().all(is_like_first) {
                return first;
            }
            let is_deleted = others.iter().chain([&first]).any(|change| change.status == FileStatus::Deleted);
            let status = if is_deleted { FileStatus::Deleted } else { FileStatus::Modified };
            return Change { path: first.path, status, old_path: None };
        }
        let before = self.before.as_ref().map(|side| side.path.clone());
        let after = self.after.as_ref().map(|side| side.path.clone());
        let status = match (&before, &after) {
            (None, _) => FileStatus::Added,
            (_, None) => FileStatus::Deleted,
            _ => FileStatus::Modified,
        };
        let old_path = before.clone().filter(|before| after.as_ref().is_some_and(|after| after != before));
        Change { path: plain(&after.or(before).unwrap_or_default()), status, old_path: old_path.map(|path| plain(&path)) }
    }

    /// Whether it is of a file at one of the paths, or below it (`FileHistoryUtil.affectsFile`, `affectsDirectory`).
    fn affects(&self, paths: &[String]) -> bool {
        let change = self.as_change();
        let files = || std::iter::once(&change.path).chain(&change.old_path);
        paths.iter().any(|path| match path.strip_suffix('/') {
            Some(folder) => files().any(|file| file.starts_with(folder)),
            None => files().any(|file| file == MachinePath::new(path)),
        })
    }

    /// The sides that are compared. IntelliJ shows a merge between both of its parents, or without the one that doesn't have the
    /// file (`MergedChangeDiffRequestProvider.createRequest`).
    pub(crate) fn compared(&self) -> [Option<&Side>; 2] {
        fn sides(change: &LogChange) -> [Option<&Side>; 2] {
            [change.before.as_ref(), change.after.as_ref()]
        }
        let [left, right] = &self.to_parents[..] else { return sides(self) };
        match (sides(left), right.before.as_ref()) {
            ([None, merged], right) => [merged, right],
            ([left, None], Some(right)) => [left, Some(right)],
            // Without a viewer for three texts, the merge against its first parent.
            ([left, merged], _) => [left, merged],
        }
    }
}

/// `VcsLogUtil.collectChanges`: the commits' changes (each commit's, in the table's order, the
/// newest first) from the oldest commit on, merged by `zip_changes`.
pub(crate) fn collect_changes(commits: &[Vec<LogChange>]) -> Vec<LogChange> {
    zip_changes(commits.iter().rev().flatten().cloned().collect())
}

/// `CommittedChangesTreeBrowser.zipChanges`: changes in commit order merged where a change
/// starts at the file an earlier one ended at, into one from the earlier one's before to the
/// later one's after; a file added and then deleted drops out. The changes keep the order of the
/// paths they end at, deletions placed at the path they deleted.
pub(crate) fn zip_changes(changes: Vec<LogChange>) -> Vec<LogChange> {
    // `MultiMap.createLinked`, keyed by the path after: the keys in the order they came.
    let mut keys: Vec<Option<MachinePathBuf>> = Vec::new();
    let mut buckets: Vec<Vec<LogChange>> = Vec::new();
    let put = |keys: &mut Vec<Option<MachinePathBuf>>,
               buckets: &mut Vec<Vec<LogChange>>,
               key: Option<MachinePathBuf>,
               change: LogChange| match keys.iter().position(|k| *k == key) {
        Some(index) => buckets[index].push(change),
        None => {
            keys.push(key);
            buckets.push(vec![change]);
        }
    };
    for change in changes {
        let after_path = change.after.as_ref().map(|side| side.path.clone());
        let Some(before_path) = change.before.as_ref().map(|side| side.path.clone()) else {
            put(&mut keys, &mut buckets, after_path, change);
            continue;
        };
        let bucket = keys.iter().position(|key| key.as_ref() == Some(&before_path)).filter(|&index| !buckets[index].is_empty());
        let Some(index) = bucket else {
            put(&mut keys, &mut buckets, after_path, change);
            continue;
        };
        let old = buckets[index].remove(0);
        if old.before.is_some() || change.after.is_some() {
            put(&mut keys, &mut buckets, after_path, LogChange::new(old.before, change.after));
        }
    }
    // The deletions put at the paths they deleted.
    if let Some(index) = keys.iter().position(Option::is_none) {
        keys.remove(index);
        let deleted = buckets.remove(index);
        for change in deleted {
            let path = change.before.as_ref().map(|side| side.path.clone());
            put(&mut keys, &mut buckets, path, change);
        }
    }
    buckets.into_iter().flatten().collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::{on_worker, wait};

    fn side(hash: &str, path: &str) -> Option<Side> {
        Some(Side { hash: hash.into(), path: path.into() })
    }

    #[test]
    fn consecutive_changes_merge() {
        // The table's order: the newest commit first.
        let newest = vec![LogChange::new(side("b", "a.rs"), side("c", "a.rs"))];
        let oldest = vec![
            LogChange::new(side("a", "a.rs"), side("b", "a.rs")),
            LogChange::new(None, side("b", "new.rs")),
            LogChange::new(side("a", "old.rs"), side("b", "moved.rs")),
        ];
        let middle = vec![LogChange::new(side("b", "new.rs"), None), LogChange::new(side("b", "moved.rs"), side("c", "moved.rs"))];
        let changes = collect_changes(&[newest, middle, oldest]);
        assert_eq!(
            changes,
            [LogChange::new(side("a", "a.rs"), side("c", "a.rs")), LogChange::new(side("a", "old.rs"), side("c", "moved.rs")),]
        );
        assert_eq!(changes[1].as_change().old_path, Some("old.rs".into()));
    }

    #[test]
    fn deletions_go_where_their_file_was() {
        let changes = zip_changes(vec![LogChange::new(side("a", "x.rs"), None), LogChange::new(side("a", "y.rs"), side("b", "y.rs"))]);
        assert_eq!(changes[0].after, side("b", "y.rs"));
        assert_eq!(changes[1].as_change().status, FileStatus::Deleted);
    }

    /// A repository with a merge that changes files itself, and its hash and parents.
    pub(crate) fn merge(dir: &MachinePath) -> (jolt_git::Repository, String, Vec<String>) {
        std::fs::create_dir_all(dir.as_local().unwrap()).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").current_dir(dir.as_local().unwrap()).args(args).output().unwrap();
            assert!(output.status.success(), "{args:?} {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        let write = |file: &str, line: &str| {
            let lines: String = (1..20).map(|at| format!("{file} {at}\n")).collect();
            std::fs::write(dir.join(file).as_local().unwrap(), format!("{line}\n{lines}")).unwrap();
        };
        git(&["init", "-q", "-b", "main"]);
        for (name, value) in [("user.name", "A"), ("user.email", "a@b"), ("core.autocrlf", "false")] {
            git(&["config", name, value]);
        }
        let commit = |message: &str| {
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", message]);
        };
        ["both", "gone", "old", "left", "right"].iter().for_each(|file| write(file, "base"));
        commit("base");
        git(&["checkout", "-q", "-b", "side"]);
        ["both", "right"].iter().for_each(|file| write(file, "right side"));
        git(&["mv", "old", "moved"]);
        commit("right side");
        git(&["checkout", "-q", "main"]);
        ["both", "left", "new"].iter().for_each(|file| write(file, "left side"));
        commit("left side");
        git(&["merge", "-q", "--no-commit", "-X", "ours", "side"]);
        ["both", "new", "added"].iter().for_each(|file| write(file, "merged"));
        std::fs::write(
            dir.join("moved").as_local().unwrap(),
            std::fs::read_to_string(dir.join("moved").as_local().unwrap()).unwrap() + "merged\n",
        )
        .unwrap();
        std::fs::remove_file(dir.join("gone").as_local().unwrap()).unwrap();
        commit("merge");
        let hash = git(&["rev-parse", "HEAD"]);
        let parents = git(&["log", "-1", "--format=%P"]).split(' ').map(str::to_owned).collect();
        (jolt_git::Repository::discover(dir.as_local().unwrap()).unwrap(), hash, parents)
    }

    #[gpui::test]
    fn merges_have_changes_of_their_own(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("jolt-merge-{}", std::process::id()));
        let (repository, hash, parents) = merge(MachinePath::new(&dir));
        let repository = on_worker(&repository, cx);
        let changes = wait(CommitChanges::read(&repository, &hash, &parents), cx).unwrap();
        let listed = |changes: &[LogChange]| {
            changes.iter().map(LogChange::as_change).map(|change| (change.path.display().to_string(), change.status)).collect::<Vec<_>>()
        };
        let own = [
            ("added", FileStatus::Added),
            ("both", FileStatus::Modified),
            ("gone", FileStatus::Deleted),
            // Renamed as against the one, changed as against the other.
            ("moved", FileStatus::Modified),
            // Not there in the second parent.
            ("new", FileStatus::Modified),
        ];
        assert_eq!(listed(&changes.own), own.map(|(path, status)| (path.to_owned(), status)));
        let to_parents: Vec<_> = changes.to_parents.iter().map(|parent| (parent.subject.as_str(), parent.changes.len())).collect();
        assert_eq!(to_parents, [("left side", 6), ("right side", 6)]);
        assert_eq!(changes.size(), 12);

        // A change is taken back or made again as against the first parent.
        let own = |path: &str| changes.own.iter().find(|change| change.as_change().path == MachinePath::new(path)).unwrap();
        fn sides(sides: [Option<&Side>; 2]) -> [Option<(&str, &str)>; 2] {
            sides.map(|side| side.map(|side| (side.hash.as_str(), side.path.to_str().unwrap())))
        }
        let [left, right] = [parents[0].as_str(), parents[1].as_str()];
        let hash = hash.as_str();
        let moved = own("moved");
        assert_eq!(sides([moved.before.as_ref(), moved.after.as_ref()]), [Some((left, "old")), Some((hash, "moved"))]);
        // Where a parent doesn't have the file, the others are compared.
        assert_eq!(sides(moved.compared()), [Some((left, "old")), Some((hash, "moved"))]);
        assert_eq!(sides(own("new").compared()), [Some((left, "new")), Some((hash, "new"))]);
        assert_eq!(sides(own("gone").compared()), [Some((left, "gone")), Some((right, "gone"))]);
        assert_eq!(sides(own("added").compared()), [Some((hash, "added")), None]);

        let affected = changes.clone().affecting(&["both".into(), "old".into(), "none/".into()]);
        assert_eq!(listed(&affected.own), [("both".to_owned(), FileStatus::Modified)]);
        // The renamed file by its old name too, where it is renamed.
        assert_eq!(listed(&affected.to_parents[0].changes).len(), 2);
        assert_eq!(listed(&affected.to_parents[1].changes).len(), 1);

        let base = repository.here().resolve(&format!("{left}^")).unwrap();
        let first = wait(CommitChanges::read(&repository, &base, &[]), cx).unwrap();
        assert_eq!((first.own.len(), first.to_parents.len()), (5, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
