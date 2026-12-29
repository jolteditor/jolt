// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/SimpleRefGroup.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/DetachedHeadRefGroup.kt
// - plugins/git4idea/backend/src/log/GitRefManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TooltipReferencesPanel.java

//! The references of the log's repository (`RefsModel`): its branches and tags, `HEAD` and the
//! current branch, and how a commit's are shown.

use std::collections::HashMap;

use jolt_git::{Ref, RefKind};

use crate::commit_details::{self, LabelKey};
use crate::commit_table::labels::{RefColor, TooltipLine};
use crate::push_dialog::is_branch_protected;

/// `GitRefManager.REMOTE_TABLE_SEPARATOR`.
const REMOTE_TABLE_SEPARATOR: &str = " & ";

#[derive(Default, PartialEq)]
pub(crate) struct LogRefs {
    pub(crate) refs: Vec<Ref>,
    /// The repository's remotes (`GitRepository.getRemotes`).
    pub(crate) remotes: Vec<String>,
    pub(crate) head: Option<String>,
    pub(crate) current_branch: Option<String>,
    /// The branch being rebased, while no branch is checked out.
    pub(crate) rebased_branch: Option<String>,
}

/// References with one label (`RefGroup`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RefGroup {
    pub(crate) name: String,
    /// The type of each reference, by its color.
    pub(crate) refs: Vec<RefColor>,
    /// `HEAD` with no branch checked out (`DetachedHeadRefGroup`).
    pub(crate) detached_head: bool,
}

impl RefGroup {
    fn of<'a>(name: &str, refs: impl IntoIterator<Item = &'a Ref>) -> Self {
        Self { name: name.to_owned(), refs: refs.into_iter().map(|r| RefColor::of(r.kind)).collect(), detached_head: false }
    }

    /// `getColors`: the color of each type among the references, twice for a type with several.
    pub(crate) fn colors(&self) -> Vec<RefColor> {
        RefColor::shown_for(&self.refs)
    }
}

impl LogRefs {
    /// A commit's references as its labels show them (`GitRefManager.groupForTable`), a group a label: the current branch, then
    /// the local branches that another repository has here too, "origin & main" each, then the rest. The first one also stands for
    /// `HEAD`, which has one of its own while no branch is checked out. `compact` has one label for them all, unless there are
    /// only tracked branches.
    pub(crate) fn label_groups(&self, hash: &str, compact: bool, tag_names: bool) -> Vec<RefGroup> {
        let refs = self.refs_of(hash);
        let tracked: Vec<(&Ref, &Ref, String)> = refs
            .iter()
            .filter(|r| r.kind == RefKind::LocalBranch)
            .filter_map(|local| self.tracked_group(local, &refs).map(|(remote, name)| (*local, remote, name)))
            .collect();
        let is_tracked = |r: &Ref| tracked.iter().any(|(local, remote, _)| std::ptr::eq(*local, r) || std::ptr::eq(*remote, r));
        let mut rest: Vec<&Ref> = refs.iter().copied().filter(|r| !is_tracked(r)).collect();
        let current = rest.iter().position(|r| r.kind == RefKind::LocalBranch && self.is_current(&r.name)).map(|index| rest.remove(index));
        let mut groups: Vec<RefGroup> = current.map(|r| RefGroup::of(&r.name, [r])).into_iter().collect();
        groups.extend(tracked.iter().map(|(local, remote, name)| RefGroup::of(name, [*local, *remote])));
        let mut groups = Self::with_rest(groups, &rest, compact, tag_names);
        if self.head.as_deref() == Some(hash) {
            if self.current_branch.is_none() {
                groups.insert(0, RefGroup { name: String::new(), refs: vec![RefColor::Head], detached_head: true });
            } else if let Some(first) = groups.first_mut() {
                first.refs.insert(0, RefColor::Head);
            } else {
                groups.push(RefGroup { name: String::new(), refs: vec![RefColor::Head], detached_head: false });
            }
        }
        groups
    }

    /// `SimpleRefGroup.buildGroups`: the groups with those of the other references, by their type; or all in one with the
    /// name of the first.
    fn with_rest(mut groups: Vec<RefGroup>, rest: &[&Ref], compact: bool, tag_names: bool) -> Vec<RefGroup> {
        let Some(first) = rest.first() else { return groups };
        let shown = |r: &Ref| if r.kind != RefKind::Tag || tag_names { r.name.clone() } else { String::new() };
        if compact {
            let name = groups.first().map_or_else(|| shown(first), |group| group.name.clone());
            let refs = groups.into_iter().flat_map(|group| group.refs).chain(rest.iter().map(|r| RefColor::of(r.kind)));
            return vec![RefGroup { name, refs: refs.collect(), detached_head: false }];
        }
        let mut kinds: Vec<RefKind> = Vec::new();
        for r in rest {
            if !kinds.contains(&r.kind) {
                kinds.push(r.kind);
            }
        }
        for kind in kinds {
            let mut of_kind = rest.iter().copied().filter(|r| r.kind == kind).peekable();
            if kind == RefKind::Tag {
                let name = of_kind.peek().map(|r| shown(r)).unwrap_or_default();
                groups.push(RefGroup::of(&name, of_kind));
            } else {
                groups.extend(of_kind.map(|r| RefGroup::of(&r.name, [r])));
            }
        }
        groups
    }

    /// `createTrackedGroup`: the remote branch that `local` tracks when it points here too, or else one of the remotes'
    /// branches named after it, and "remote & local".
    fn tracked_group<'a>(&self, local: &Ref, refs: &[&'a Ref]) -> Option<(&'a Ref, String)> {
        let remote_branch = |name: &str| refs.iter().copied().find(|r| r.kind == RefKind::RemoteBranch && r.name == name);
        let group = |remote: &str, branch: &'a Ref| (branch, format!("{remote}{REMOTE_TABLE_SEPARATOR}{}", local.name));
        let tracked = local.upstream.as_ref().and_then(|(remote, upstream)| Some(group(remote, remote_branch(upstream)?)));
        let named_alike =
            || self.remotes.iter().find_map(|remote| Some(group(remote, remote_branch(&format!("{remote}/{}", local.name))?)));
        tracked.or_else(named_alike)
    }

    /// The local branches at a commit, in the log's label order, but the current one
    /// (`GitCheckoutActionGroup.getRefNames`).
    pub(crate) fn checkout_branches(&self, hash: &str) -> Vec<String> {
        self.refs_of(hash)
            .into_iter()
            .filter(|r| r.kind == RefKind::LocalBranch && self.current_branch.as_deref() != Some(r.name.as_str()))
            .map(|r| r.name.clone())
            .collect()
    }

    /// `findProtectedRemoteBranch`: the first of the remote branches that is protected and among the `containing` ones.
    pub(crate) fn protected_remote_branch(&self, containing: &[String], patterns: &str) -> Option<&str> {
        let is_protected = |r: &&Ref| {
            let name = r.name.split_once('/').map_or(r.name.as_str(), |(_, name)| name);
            r.kind == RefKind::RemoteBranch && is_branch_protected(name, patterns) && containing.contains(&r.name)
        };
        self.refs.iter().find(is_protected).map(|r| r.name.as_str())
    }

    fn key(&self, r: &Ref) -> LabelKey {
        LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: self.is_current(&r.name) }
    }

    /// Whether a local branch is `GitRepository.getCurrentBranch`: the one being rebased, too.
    fn is_current(&self, branch: &str) -> bool {
        self.current_branch.as_ref().or(self.rebased_branch.as_ref()).is_some_and(|current| current == branch)
    }

    /// The names of all references with their commits, `HEAD` among them, in the labels' order (`VcsGoToRefComparator`).
    pub(crate) fn all(&self) -> Vec<(String, String)> {
        let mut all: Vec<(LabelKey, &str)> = self.refs.iter().map(|r| (self.key(r), r.target.as_str())).collect();
        all.extend(self.head.as_deref().map(|head| (LabelKey::head(), head)));
        all.sort_by(|(a, _), (b, _)| commit_details::labels_cmp(a, b));
        all.into_iter().map(|(key, commit)| (key.name, commit.to_owned())).collect()
    }

    /// The references on a commit in the labels' order, without `HEAD`.
    pub(crate) fn refs_of(&self, hash: &str) -> Vec<&Ref> {
        let mut refs: Vec<&Ref> = self.refs.iter().filter(|r| r.target == hash).collect();
        refs.sort_by(|a, b| commit_details::labels_cmp(&self.key(a), &self.key(b)));
        refs
    }

    /// The references that are branches (`isBranch`: the head, local and remote branches) on the
    /// commits `on` takes, in the labels' order.
    pub(crate) fn branches_where(&self, on: impl Fn(&str) -> bool) -> Vec<LabelKey> {
        let mut branches: Vec<LabelKey> =
            self.refs.iter().filter(|r| r.kind != RefKind::Tag && on(&r.target)).map(|r| self.key(r)).collect();
        if self.head.as_deref().is_some_and(on) {
            branches.push(LabelKey::head());
        }
        branches.sort_by(commit_details::labels_cmp);
        branches
    }

    /// The tags on a commit, in the labels' order.
    pub(crate) fn tags_on(&self, hash: &str) -> Vec<LabelKey> {
        let mut tags: Vec<LabelKey> =
            self.refs.iter().filter(|r| r.kind == RefKind::Tag && r.target == hash).map(|r| self.key(r)).collect();
        tags.sort_by(commit_details::labels_cmp);
        tags
    }

    /// What branches lead to, local and remote ones, and `HEAD` (`RefsModel.getBranches`).
    pub(crate) fn branch_targets(&self) -> impl Iterator<Item = &str> {
        let branches = self.refs.iter().filter(|r| r.kind != RefKind::Tag);
        branches.map(|r| r.target.as_str()).chain(self.head.as_deref())
    }

    /// The graph's heads in order of importance (`HeadCommitsComparator`), and each head's best
    /// reference (`RefsModel.getRefForHeadCommit`: the first of its references, `HEAD` among them,
    /// by `getBranchLayoutComparator`), which colors its branch; `row` gives a commit's row.
    pub(crate) fn graph_heads(&self, row: impl Fn(&str) -> Option<usize>) -> (Vec<usize>, HashMap<usize, String>) {
        let head_row = self.head.as_deref().and_then(&row);
        let mut best: HashMap<usize, LabelKey> = HashMap::new();
        let keys = self
            .refs
            .iter()
            .filter_map(|r| row(&r.target).map(|row| (row, LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: false })))
            .chain(head_row.map(|row| (row, LabelKey::head())));
        for (row, key) in keys {
            match best.get(&row) {
                Some(current) if commit_details::layout_cmp(current, &key).is_le() => {}
                _ => {
                    best.insert(row, key);
                }
            }
        }
        let mut heads: Vec<usize> = best.keys().copied().collect();
        heads.sort_by(|a, b| commit_details::layout_cmp(&best[a], &best[b]));
        let head_refs = best.into_iter().map(|(row, key)| (row, key.name)).collect();
        (heads, head_refs)
    }

    /// A commit's references as its labels' tooltip lists them (`TooltipReferencesPanel`):
    /// sorted by `getLabelsOrderComparator`, the first `REFS_LIMIT`, grouped by type in their
    /// order; and how many more there are.
    fn tooltip_refs(&self, hash: &str) -> (Vec<(RefColor, Vec<String>)>, usize) {
        const REFS_LIMIT: usize = 10;
        let mut refs = self.branches_where(|target| target == hash);
        refs.extend(self.tags_on(hash));
        refs.sort_by(commit_details::labels_cmp);
        let more = refs.len().saturating_sub(REFS_LIMIT);
        let mut groups: Vec<(RefColor, Vec<String>)> = Vec::new();
        for key in refs.into_iter().take(REFS_LIMIT) {
            let color = key.color();
            match groups.iter_mut().find(|(group, _)| *group == color) {
                Some((_, names)) => names.push(key.name),
                None => groups.push((color, vec![key.name])),
            }
        }
        (groups, more)
    }

    /// The tooltip's lines (`ReferencesPanel.update`): each reference with a comma unless it ends
    /// its group, the group's first with its type's tag (two when the group has several), the
    /// rest with room for two; then the rest label.
    pub(crate) fn refs_tooltip_lines(&self, hash: &str) -> (Vec<TooltipLine>, bool) {
        let (groups, more) = self.tooltip_refs(hash);
        let multiple = groups.iter().any(|(_, names)| names.len() > 1);
        let mut lines = Vec::new();
        for (color, names) in &groups {
            for (index, name) in names.iter().enumerate() {
                let ending = if index + 1 != names.len() { "," } else { "" };
                let icon = (index == 0).then_some((*color, if names.len() > 1 { 2 } else { 1 }));
                lines.push((icon, format!("{name}{ending}")));
            }
        }
        if more > 0 {
            lines.push((None, format!("... {more} more in details pane")));
        }
        (lines, multiple)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_a(name: &str, kind: RefKind) -> Ref {
        Ref { name: name.into(), kind, target: "a".into(), upstream: None }
    }

    fn log_refs(refs: Vec<Ref>) -> LogRefs {
        LogRefs { refs, remotes: vec!["origin".into()], ..Default::default() }
    }

    /// Each label's name and how many references it stands for.
    fn labels(refs: &LogRefs, compact: bool, tag_names: bool) -> Vec<(String, usize)> {
        refs.label_groups("a", compact, tag_names).into_iter().map(|group| (group.name, group.refs.len())).collect()
    }

    fn named(labels: &[(&str, usize)]) -> Vec<(String, usize)> {
        labels.iter().map(|(name, count)| (name.to_string(), *count)).collect()
    }

    #[test]
    fn labels_name_the_references_of_a_commit() {
        use RefKind::{LocalBranch, RemoteBranch, Tag};
        let refs = log_refs(vec![at_a("fix", LocalBranch), at_a("origin/other", RemoteBranch), at_a("v1", Tag), at_a("v2", Tag)]);
        assert_eq!(labels(&refs, true, false), named(&[("fix", 4)]));
        let separate = labels(&refs, false, false);
        assert_eq!(separate.iter().map(|(_, count)| count).sum::<usize>(), 4);
        assert!(separate.contains(&("fix".into(), 1)) && separate.contains(&("origin/other".into(), 1)));
        assert!(separate.contains(&(String::new(), 2)), "tags have one label without a name: {separate:?}");
        assert!(labels(&refs, false, true).iter().any(|(name, count)| name.starts_with('v') && *count == 2));

        let tag = log_refs(vec![at_a("v1", Tag)]);
        assert_eq!((labels(&tag, true, false), labels(&tag, true, true)), (named(&[("", 1)]), named(&[("v1", 1)])));
        assert!(refs.label_groups("b", true, false).is_empty());
    }

    #[test]
    fn finds_the_protected_branch_with_a_commit() {
        use RefKind::{LocalBranch, RemoteBranch};
        let refs = log_refs(vec![at_a("main", LocalBranch), at_a("origin/fix", RemoteBranch), at_a("origin/main", RemoteBranch)]);
        let protected = |containing: &[&str]| {
            let containing: Vec<String> = containing.iter().map(|name| name.to_string()).collect();
            refs.protected_remote_branch(&containing, "master;main").map(str::to_owned)
        };
        assert_eq!(protected(&["HEAD", "main", "origin/fix"]), None, "the local one isn't");
        assert_eq!(protected(&["HEAD", "origin/fix", "origin/main"]).as_deref(), Some("origin/main"));
    }

    #[test]
    fn tracked_branches_share_a_label() {
        use RefKind::{LocalBranch, RemoteBranch};
        let mut tracking = at_a("mine", LocalBranch);
        tracking.upstream = Some(("origin".into(), "origin/theirs".into()));
        let mut refs =
            log_refs(vec![at_a("main", LocalBranch), at_a("origin/main", RemoteBranch), tracking, at_a("origin/theirs", RemoteBranch)]);
        let pairs = named(&[("origin & main", 2), ("origin & mine", 2)]);
        // IntelliJ leaves them apart in the compact view, too.
        assert_eq!((labels(&refs, false, false), labels(&refs, true, false)), (pairs.clone(), pairs));
        refs.refs.push(at_a("other", LocalBranch));
        assert_eq!(labels(&refs, true, false), named(&[("origin & main", 5)]));
        assert_eq!(labels(&refs, false, false), named(&[("origin & main", 2), ("origin & mine", 2), ("other", 1)]));
    }

    #[test]
    fn the_head_joins_the_first_label_or_has_its_own() {
        use RefKind::LocalBranch;
        let mut refs = log_refs(vec![at_a("fix", LocalBranch), at_a("main", LocalBranch)]);
        refs.head = Some("a".into());
        refs.current_branch = Some("main".into());
        assert_eq!(labels(&refs, false, false), named(&[("main", 2), ("fix", 1)]));
        refs.current_branch = None;
        refs.rebased_branch = Some("main".into());
        assert_eq!(labels(&refs, true, false), named(&[("", 1), ("main", 2)]));
        assert!(refs.label_groups("a", true, false)[0].detached_head);
    }
}
