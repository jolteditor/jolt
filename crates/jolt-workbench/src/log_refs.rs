// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/SimpleRefGroup.kt
// - plugins/git4idea/backend/src/log/GitRefManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TooltipReferencesPanel.java

//! The references of the log's repository (`RefsModel`): its branches and tags, `HEAD` and the
//! current branch, and how a commit's are shown.

use std::collections::HashMap;

use jolt_git::{Ref, RefKind};

use crate::commit_details::{self, LabelKey};
use crate::commit_table::labels::{RefColor, RefLabel, TooltipLine};

/// `GitRefManager.REMOTE_TABLE_SEPARATOR`.
const REMOTE_TABLE_SEPARATOR: &str = " & ";

#[derive(Default)]
pub(crate) struct LogRefs {
    pub(crate) refs: Vec<Ref>,
    /// The repository's remotes (`GitRepository.getRemotes`).
    pub(crate) remotes: Vec<String>,
    pub(crate) head: Option<String>,
    pub(crate) current_branch: Option<String>,
}

impl LogRefs {
    /// The label of a commit's references (`GitRefManager.groupForTable` with
    /// `SimpleRefGroup.buildGroups`, compact): one group holding them all with `HEAD` first,
    /// named after the first of its groups. A local branch and the remote branch it tracks pair
    /// up as "origin & master" (`createTrackedGroup`); the current branch, unless paired, comes
    /// before the pairs; with neither, the first reference names it when it is a branch.
    pub(crate) fn ref_label(&self, hash: &str) -> Option<RefLabel> {
        let refs = self.refs_of(hash);
        let head = self.head.as_deref() == Some(hash);
        if refs.is_empty() && !head {
            return None;
        }
        let tracked: Vec<(&str, String)> = refs
            .iter()
            .filter(|r| r.kind == RefKind::LocalBranch)
            .filter_map(|local| self.tracked_group(local, &refs).map(|name| (local.name.as_str(), name)))
            .collect();
        let current = self
            .current_branch
            .as_deref()
            .filter(|current| refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == *current))
            .filter(|current| !tracked.iter().any(|(local, _)| local == current));
        let name = match (current, tracked.first(), refs.first()) {
            (Some(current), _, _) => current.to_owned(),
            (None, Some((_, name)), _) => name.clone(),
            (None, None, Some(first)) if first.kind != RefKind::Tag => first.name.clone(),
            _ => String::new(),
        };
        let mut types: Vec<RefColor> = Vec::new();
        if head {
            types.push(RefColor::Head);
        }
        types.extend(refs.iter().map(|r| match r.kind {
            RefKind::LocalBranch => RefColor::LocalBranch,
            RefKind::RemoteBranch => RefColor::RemoteBranch,
            RefKind::Tag => RefColor::Tag,
        }));
        let mut colors = Vec::new();
        let mut seen: Vec<RefColor> = Vec::new();
        for color in &types {
            if seen.contains(color) {
                continue;
            }
            seen.push(*color);
            colors.push(*color);
            if types.iter().filter(|other| *other == color).count() > 1 {
                colors.push(*color);
            }
        }
        Some(RefLabel { name, colors })
    }

    /// `createTrackedGroup`: "remote & local" when the remote branch `local` tracks points here
    /// too, or else one of the remotes' branches named after it.
    fn tracked_group(&self, local: &Ref, refs: &[&Ref]) -> Option<String> {
        let remote_branch = |name: &str| refs.iter().any(|r| r.kind == RefKind::RemoteBranch && r.name == name);
        if let Some((remote, upstream)) = &local.upstream
            && remote_branch(upstream)
        {
            return Some(format!("{remote}{REMOTE_TABLE_SEPARATOR}{}", local.name));
        }
        self.remotes
            .iter()
            .find(|remote| remote_branch(&format!("{remote}/{}", local.name)))
            .map(|remote| format!("{remote}{REMOTE_TABLE_SEPARATOR}{}", local.name))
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

    fn key(&self, r: &Ref) -> LabelKey {
        LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: self.current_branch.as_deref() == Some(r.name.as_str()) }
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

    /// The graph's heads in order of importance (`HeadCommitsComparator`), and each head's best
    /// reference (`RefsModel.getRefForHeadCommit`: the first of its references, `HEAD` among them,
    /// by `getBranchLayoutComparator`), which colors its branch; `rows` gives each commit's row.
    pub(crate) fn graph_heads(&self, rows: &HashMap<&str, usize>) -> (Vec<usize>, HashMap<usize, String>) {
        let head_row = self.head.as_deref().and_then(|hash| rows.get(hash).copied());
        let mut best: HashMap<usize, LabelKey> = HashMap::new();
        let keys = self
            .refs
            .iter()
            .filter_map(|r| {
                rows.get(r.target.as_str()).map(|&row| (row, LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: false }))
            })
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
