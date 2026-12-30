// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/RefsModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/graph/HeadCommitsComparator.java
// - plugins/git4idea/backend/src/log/GitRefManager.kt (GitLabelComparator, GitBranchLayoutComparator)

//! The references of the log's repository (`RefsModel`): its branches and tags, `HEAD` and the current branch, and their order.

use std::cmp::Ordering;
use std::collections::HashMap;

use jolt_git::{Ref, RefKind};
use jolt_util::strings::natural_compare;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogRefs {
    pub refs: Vec<Ref>,
    /// The repository's remotes (`GitRepository.getRemotes`).
    pub remotes: Vec<String>,
    pub head: Option<String>,
    pub current_branch: Option<String>,
    /// The branch being rebased, while no branch is checked out.
    pub rebased_branch: Option<String>,
}

impl LogRefs {
    fn key(&self, r: &Ref) -> LabelKey {
        LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: self.is_current(&r.name) }
    }

    /// Whether a local branch is `GitRepository.getCurrentBranch`: the one being rebased, too.
    pub fn is_current(&self, branch: &str) -> bool {
        self.current_branch.as_ref().or(self.rebased_branch.as_ref()).is_some_and(|current| current == branch)
    }

    /// The names of all references with their commits, `HEAD` among them, in the labels' order (`VcsGoToRefComparator`).
    pub fn all(&self) -> Vec<(String, String)> {
        let mut all: Vec<(LabelKey, &str)> = self.refs.iter().map(|r| (self.key(r), r.target.as_str())).collect();
        all.extend(self.head.as_deref().map(|head| (LabelKey::head(), head)));
        all.sort_by(|(a, _), (b, _)| labels_cmp(a, b));
        all.into_iter().map(|(key, commit)| (key.name, commit.to_owned())).collect()
    }

    /// The references on a commit in the labels' order, without `HEAD`.
    pub fn refs_of(&self, hash: &str) -> Vec<&Ref> {
        let mut refs: Vec<&Ref> = self.refs.iter().filter(|r| r.target == hash).collect();
        refs.sort_by(|a, b| labels_cmp(&self.key(a), &self.key(b)));
        refs
    }

    /// The references that are branches (`isBranch`: the head, local and remote branches) on the
    /// commits `on` takes, in the labels' order.
    pub fn branches_where(&self, on: impl Fn(&str) -> bool) -> Vec<LabelKey> {
        let mut branches: Vec<LabelKey> =
            self.refs.iter().filter(|r| r.kind != RefKind::Tag && on(&r.target)).map(|r| self.key(r)).collect();
        if self.head.as_deref().is_some_and(on) {
            branches.push(LabelKey::head());
        }
        branches.sort_by(labels_cmp);
        branches
    }

    /// The tags on a commit, in the labels' order.
    pub fn tags_on(&self, hash: &str) -> Vec<LabelKey> {
        let mut tags: Vec<LabelKey> =
            self.refs.iter().filter(|r| r.kind == RefKind::Tag && r.target == hash).map(|r| self.key(r)).collect();
        tags.sort_by(labels_cmp);
        tags
    }

    /// What branches lead to, local and remote ones, and `HEAD` (`RefsModel.getBranches`).
    pub fn branch_targets(&self) -> impl Iterator<Item = &str> {
        let branches = self.refs.iter().filter(|r| r.kind != RefKind::Tag);
        branches.map(|r| r.target.as_str()).chain(self.head.as_deref())
    }

    /// The graph's heads in order of importance (`HeadCommitsComparator`), and each head's best
    /// reference (`RefsModel.getRefForHeadCommit`: the first of its references, `HEAD` among them,
    /// by `getBranchLayoutComparator`), which colors its branch; `row` gives a commit's row.
    pub fn graph_heads(&self, row: impl Fn(&str) -> Option<usize>) -> (Vec<usize>, HashMap<usize, String>) {
        let head_row = self.head.as_deref().and_then(&row);
        let mut best: HashMap<usize, LabelKey> = HashMap::new();
        let keys = self
            .refs
            .iter()
            .filter_map(|r| row(&r.target).map(|row| (row, LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: false })))
            .chain(head_row.map(|row| (row, LabelKey::head())));
        for (row, key) in keys {
            match best.get(&row) {
                Some(current) if layout_cmp(current, &key).is_le() => {}
                _ => {
                    best.insert(row, key);
                }
            }
        }
        let mut heads: Vec<usize> = best.keys().copied().collect();
        heads.sort_by(|a, b| layout_cmp(&best[a], &best[b]));
        let head_refs = best.into_iter().map(|(row, key)| (row, key.name)).collect();
        (heads, head_refs)
    }
}

/// `GitLabelComparator`: the head, the current branch, main or master, origin's, other local
/// branches, remote branches and tags, then by name (`NaturalComparator`).
pub fn labels_cmp(a: &LabelKey, b: &LabelKey) -> Ordering {
    a.rank().cmp(&b.rank()).then_with(|| natural_compare(&a.name, &b.name))
}

/// `GitBranchLayoutComparator`: which reference of a head commit leads the graph's layout and
/// colors its branch: origin's master or main, remote branches, master or main, local branches,
/// tags, then `HEAD`; then by name.
pub fn layout_cmp(a: &LabelKey, b: &LabelKey) -> Ordering {
    a.layout_rank().cmp(&b.layout_rank()).then_with(|| natural_compare(&a.name, &b.name))
}

/// A reference as `GitLabelComparator` sees it.
pub struct LabelKey {
    pub name: String,
    pub kind: RefKind,
    pub head: bool,
    pub current: bool,
}

impl LabelKey {
    pub fn head() -> Self {
        Self { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false }
    }

    fn layout_rank(&self) -> usize {
        if self.head {
            return 6;
        }
        match self.kind {
            RefKind::RemoteBranch if self.name == "origin/master" || self.name == "origin/main" => 0,
            RefKind::RemoteBranch => 1,
            RefKind::LocalBranch if self.name == "master" || self.name == "main" => 2,
            RefKind::LocalBranch => 3,
            RefKind::Tag => 4,
        }
    }

    fn rank(&self) -> usize {
        if self.head {
            return 0;
        }
        match self.kind {
            RefKind::LocalBranch if self.current => 1,
            RefKind::LocalBranch if self.name == "master" || self.name == "main" => 2,
            RefKind::RemoteBranch if self.name == "origin/master" || self.name == "origin/main" => 3,
            RefKind::LocalBranch => 4,
            RefKind::RemoteBranch => 5,
            RefKind::Tag => 6,
        }
    }
}
