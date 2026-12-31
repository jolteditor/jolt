// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryModel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsStatusMerger.kt

//! What the commits of a file's history changed.

use jolt_vcs_log::FileInCommit;

use crate::commit_table::CommitRows;
use crate::log_changes::{LogChange, Side};

/// The change that the `selected` rows stand for (`FileHistoryModel.getSelectedChange`): one commit's against those that the graph
/// shows under it, or against the next one without a graph; the first of several against the last.
pub(crate) fn selected_change(rows: &CommitRows, files: &[FileInCommit], has_graph: bool, selected: &[usize]) -> Option<LogChange> {
    let row = *selected.first()?;
    let parents: Vec<usize> = match selected {
        [_] if has_graph => rows.relatives(row, true).collect(),
        [_] => Some(row + 1).filter(|next| *next < rows.len()).into_iter().collect(),
        _ => selected.last().copied().into_iter().collect(),
    };
    let side = |row: usize| {
        let file = files.get(row).filter(|file| !file.is_deleted)?;
        Some(Side { hash: rows.hash(row)?.to_string(), path: rows.paths.paths.get(file.path)?.clone() })
    };
    let after = side(row);
    if parents.is_empty() {
        return after.map(|after| LogChange::new(None, Some(after)));
    }
    let befores: Vec<Option<Side>> =
        parents.iter().map(|parent| side(*parent)).filter(|before| before.is_some() || after.is_some()).collect();
    let first = befores.first()?.clone();
    // `VcsStatusMerger.merge`: the change from the first of several parents, unless they differ in what kind of change it is.
    if let Some(after) = &after {
        let kind = |before: &Option<Side>| before.as_ref().map(|before| (before.path != after.path).then(|| before.path.clone()));
        if befores.iter().any(|before| kind(before) != kind(&first)) {
            let before = Side { hash: rows.hash(parents[0])?.to_string(), path: after.path.clone() };
            return Some(LogChange::new(Some(before), Some(after.clone())));
        }
    }
    Some(LogChange::new(first, after))
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::{MachinePath, MachinePathBuf};
    use std::sync::Arc;

    use jolt_git::Commit;
    use jolt_protocol::GitLogRows;
    use jolt_vcs_log::{GraphBuilder, GraphKind, KnownCommits, ShownCommits};

    use super::*;
    use crate::commit_table::RowPaths;
    use crate::test_support::hash;

    fn rows(files: &[(&str, bool)], parents: &[&[usize]]) -> (CommitRows, Vec<FileInCommit>) {
        let commits: Vec<Commit> = (0..files.len())
            .map(|row| Commit { hash: hash(row), parents: parents[row].iter().map(|parent| hash(*parent)).collect(), ..Commit::default() })
            .collect();
        let graph = Arc::new(GraphBuilder::of_commits(&commits).finish(&Default::default()));
        let shown = ShownCommits::new(graph.visible_rows(None, GraphKind::Fixed, true), KnownCommits::new(commits), Default::default());
        let (_folder, repository) = crate::test_support::repository(&[("a", "a")]);
        let shown = GitLogRows { start: 0, rows: shown.rows(0..files.len(), &repository).unwrap() };
        let mut rows = CommitRows::of_view(1, files.len(), 1, vec![shown]);
        let mut paths: Vec<MachinePathBuf> = Vec::new();
        let mut path = |path: &str| {
            let known = paths.iter().position(|known| known.as_path() == MachinePath::new(path));
            known.unwrap_or_else(|| {
                paths.push(path.into());
                paths.len() - 1
            })
        };
        let files =
            files.iter().map(|(name, is_deleted)| FileInCommit { path: path(name), is_deleted: *is_deleted, is_in_revision: false });
        let files = files.collect();
        rows.paths = RowPaths { paths, of_rows: Vec::new() };
        (rows, files)
    }

    fn told(change: Option<LogChange>) -> Option<(String, String)> {
        let row = |of: &str| (0..10).find(|row| hash(*row) == of).unwrap();
        let side = |side: Option<Side>| side.map(|side| format!("c{} {}", row(&side.hash), side.path.display())).unwrap_or_default();
        change.map(|change| (side(change.before), side(change.after)))
    }

    #[test]
    fn a_rows_change_is_against_those_under_it() {
        let (rows, files) = rows(
            &[("new", false), ("new", true), ("new", false), ("new", false), ("old", false), ("old", false)],
            &[&[1], &[2], &[3, 4], &[5], &[5], &[]],
        );
        let of = |selected: &[usize], has_graph| told(selected_change(&rows, &files, has_graph, selected));
        let change = |before: &str, after: &str| Some((before.to_owned(), after.to_owned()));
        assert_eq!(of(&[], true), None);
        assert_eq!(of(&[0], true), change("", "c0 new"), "the file was deleted before");
        assert_eq!(of(&[1], true), change("c2 new", ""), "deleted there");
        assert_eq!(of(&[2], true), change("c3 new", "c2 new"), "renamed against one parent only");
        assert_eq!(of(&[2], false), change("c3 new", "c2 new"));
        assert_eq!(of(&[3], true), change("c5 old", "c3 new"));
        assert_eq!(of(&[3], false), change("c4 old", "c3 new"), "without a graph against the next row");
        assert_eq!(of(&[5], true), change("", "c5 old"));
        assert_eq!(of(&[5], false), change("", "c5 old"));
        assert_eq!(of(&[0, 2, 4], true), change("c4 old", "c0 new"), "the first against the last");
    }
}
