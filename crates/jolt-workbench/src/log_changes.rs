// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/CommittedChangesTreeBrowser.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUtil.java

//! The changes the log's changes browser shows for its selected commits: one commit's against
//! its first parent, or several commits' merged into one change per file
//! (`VcsLogUtil.collectChanges`, `CommittedChangesTreeBrowser.zipChanges`).

use std::path::PathBuf;

use jolt_git::{Change, FileStatus};

/// A side of a change: the commit and the file's path in it (`ContentRevision`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub hash: String,
    pub path: PathBuf,
}

/// A change between two revisions (`Change`): none before for an added file, none after for a
/// deleted one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogChange {
    pub before: Option<Side>,
    pub after: Option<Side>,
}

impl LogChange {
    /// A commit's change as git lists it, against the commit's first parent
    /// (`GitCommittedChangeList`).
    pub(crate) fn committed(change: &Change, hash: &str, parent: Option<&str>) -> Self {
        let before = parent
            .filter(|_| change.status != FileStatus::Added)
            .map(|parent| Side { hash: parent.to_owned(), path: change.old_path.clone().unwrap_or_else(|| change.path.clone()) });
        let after = (change.status != FileStatus::Deleted).then(|| Side { hash: hash.to_owned(), path: change.path.clone() });
        Self { before, after }
    }

    /// The change as the changes tree shows it: the file's path after (before, once deleted), its
    /// status from the sides it has, and the path it had when it moved.
    pub(crate) fn as_change(&self) -> Change {
        let before = self.before.as_ref().map(|side| side.path.clone());
        let after = self.after.as_ref().map(|side| side.path.clone());
        let status = match (&before, &after) {
            (None, _) => FileStatus::Added,
            (_, None) => FileStatus::Deleted,
            _ => FileStatus::Modified,
        };
        let old_path = before.clone().filter(|before| after.as_ref().is_some_and(|after| after != before));
        Change { path: after.or(before).unwrap_or_default(), status, old_path }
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
    let mut keys: Vec<Option<PathBuf>> = Vec::new();
    let mut buckets: Vec<Vec<LogChange>> = Vec::new();
    let put = |keys: &mut Vec<Option<PathBuf>>, buckets: &mut Vec<Vec<LogChange>>, key: Option<PathBuf>, change: LogChange| match keys
        .iter()
        .position(|k| *k == key)
    {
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
            put(&mut keys, &mut buckets, after_path, LogChange { before: old.before, after: change.after });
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
mod tests {
    use super::*;

    fn side(hash: &str, path: &str) -> Option<Side> {
        Some(Side { hash: hash.into(), path: path.into() })
    }

    #[test]
    fn consecutive_changes_merge() {
        // The table's order: the newest commit first.
        let newest = vec![LogChange { before: side("b", "a.rs"), after: side("c", "a.rs") }];
        let oldest = vec![
            LogChange { before: side("a", "a.rs"), after: side("b", "a.rs") },
            LogChange { before: None, after: side("b", "new.rs") },
            LogChange { before: side("a", "old.rs"), after: side("b", "moved.rs") },
        ];
        let middle = vec![
            LogChange { before: side("b", "new.rs"), after: None },
            LogChange { before: side("b", "moved.rs"), after: side("c", "moved.rs") },
        ];
        let changes = collect_changes(&[newest, middle, oldest]);
        assert_eq!(
            changes,
            [
                LogChange { before: side("a", "a.rs"), after: side("c", "a.rs") },
                LogChange { before: side("a", "old.rs"), after: side("c", "moved.rs") },
            ]
        );
        assert_eq!(changes[1].as_change().old_path, Some(PathBuf::from("old.rs")));
    }

    #[test]
    fn deletions_go_where_their_file_was() {
        let changes = zip_changes(vec![
            LogChange { before: side("a", "x.rs"), after: None },
            LogChange { before: side("a", "y.rs"), after: side("b", "y.rs") },
        ]);
        assert_eq!(changes[0].after, side("b", "y.rs"));
        assert_eq!(changes[1].as_change().status, FileStatus::Deleted);
    }
}
