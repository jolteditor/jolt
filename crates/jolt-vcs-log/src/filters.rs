// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchFilterModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogBranchFilterImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogDateFilterImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogFilters.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogRootFilterImpl.java

//! The log's filters besides the text filter: their values, and how they choose commits.

use std::collections::HashSet;
use std::path::PathBuf;

use jolt_git::{Ref, RefKind};

use crate::refs::LogRefs;

/// `VcsLogFilterObject.ME`: the current user, in a user filter's values.
pub const ME: &str = "*";

/// A date filter (`VcsLogDateFilterImpl`): commits made after and before these times, in
/// milliseconds since the epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateFilter {
    pub after: Option<i64>,
    pub before: Option<i64>,
}

impl DateFilter {
    /// `VcsLogDateFilterImpl.matches`: by when it was committed, in seconds since the epoch, as Git filters, strictly after and
    /// before.
    pub fn matches(&self, time: i64) -> bool {
        let time = time * 1000;
        self.after.is_none_or(|after| time > after) && self.before.is_none_or(|before| time < before)
    }
}

/// The filters besides the text filter (`VcsLogClassicFilterUi`'s models), each with the values it
/// is set to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    /// The Branch filter's values (`BranchFilterModel.getFilterPresentation`): branch names and
    /// patterns, `-` before an excluded one, full hashes and `a..b` ranges.
    pub branch: Option<Vec<String>>,
    /// The User filter's values: names, `ME` for the current user.
    pub user: Option<Vec<String>>,
    pub date: Option<DateFilter>,
    /// The Paths filter's paths (`VcsLogStructureFilter`), relative to the root, a folder's
    /// ending with a slash (`path2Text`).
    pub paths: Option<Vec<String>>,
    /// The repository's folder (`VcsLogRootFilter`), which nothing is outside of.
    pub root: Option<PathBuf>,
    /// Without merges (`VcsLogFilterObject.noMerges`).
    pub no_merges: bool,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.branch.is_none()
            && self.user.is_none()
            && self.date.is_none()
            && self.paths.is_none()
            && self.root.is_none()
            && !self.no_merges
    }

    /// Whether both let the same commits through, however their paths are ordered (`VcsLogStructureFilterImpl.equals`).
    pub fn are_same_as(&self, other: &Self) -> bool {
        let sorted = |filters: &Self| {
            let mut filters = filters.clone();
            filters.paths.iter_mut().for_each(|paths| paths.sort());
            filters
        };
        sorted(self) == sorted(other)
    }
}

/// A path without the slash that marks a folder (`FilePath.getPresentableUrl`).
pub fn plain_path(path: &str) -> &str {
    path.strip_suffix('/').unwrap_or(path)
}

/// A full hash (`VcsLogProvider.isFullHash`, Git's 40 hex digits).
pub fn is_full_hash(text: &str) -> bool {
    text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// A branch filter (`VcsLogBranchFilterImpl`, with the revision and range filters
/// `BranchFilterModel.createFilterFromPresentation` makes alongside).
#[derive(Default)]
pub struct BranchFilter {
    branches: Vec<String>,
    patterns: Vec<regex::Regex>,
    excluded_branches: Vec<String>,
    excluded_patterns: Vec<regex::Regex>,
    pub revisions: Vec<String>,
    pub ranges: Vec<(String, String)>,
}

impl BranchFilter {
    /// `createFilterFromPresentation` and `VcsLogFilterObject.fromBranchPatterns`: a value with a
    /// single `..` is a range; a full hash a revision; else a branch, a pattern when it isn't an
    /// existing branch's name and looks like a regular expression, excluded after a `-`.
    pub fn new(values: &[String], existing: &HashSet<String>) -> Self {
        let mut filter = Self::default();
        for value in values {
            if let Some(dots) = value.find("..")
                && dots > 0
                && value.rfind("..") == Some(dots)
            {
                filter.ranges.push((value[..dots].to_owned(), value[dots + 2..].to_owned()));
                continue;
            }
            if is_full_hash(value) {
                filter.revisions.push(value.clone());
                continue;
            }
            let (excluded, name) = match value.strip_prefix('-') {
                Some(name) => (true, name),
                None => (false, value.as_str()),
            };
            let pattern = (!existing.contains(name) && crate::text_filter::is_regexp(name))
                .then(|| regex::Regex::new(&format!("^(?:{name})$")).ok())
                .flatten();
            match (pattern, excluded) {
                (Some(pattern), false) => filter.patterns.push(pattern),
                (Some(pattern), true) => filter.excluded_patterns.push(pattern),
                (None, false) => filter.branches.push(name.to_owned()),
                (None, true) => filter.excluded_branches.push(name.to_owned()),
            }
        }
        filter
    }

    /// Whether the filter has branches or patterns to match (`isEmpty`, negated).
    pub fn has_branches(&self) -> bool {
        !(self.branches.is_empty() && self.patterns.is_empty() && self.excluded_branches.is_empty() && self.excluded_patterns.is_empty())
    }

    /// `matches`: included (every branch when none is) and not excluded.
    pub fn matches(&self, name: &str) -> bool {
        let matched = |branches: &[String], patterns: &[regex::Regex]| {
            branches.iter().any(|branch| branch == name) || patterns.iter().any(|pattern| pattern.is_match(name))
        };
        let included = (self.branches.is_empty() && self.patterns.is_empty()) || matched(&self.branches, &self.patterns);
        included && !matched(&self.excluded_branches, &self.excluded_patterns)
    }
}

/// Whether there are revisions among the branches `values`.
pub fn has_revisions(values: &[String], refs: &LogRefs) -> bool {
    !BranchFilter::new(values, &branch_names(&refs.refs)).revisions.is_empty()
}

/// Whether the current branch's commits get a background when the log is filtered by the branches `values`
/// (`CurrentBranchHighlighter.update`): not if they are the only ones shown.
pub fn highlights_current_branch(values: Option<&[String]>, refs: &LogRefs) -> bool {
    // `GitLogProvider.getCurrentBranch`: `HEAD` stands for a commit checked out.
    let current = refs.current_branch.as_deref().or(refs.head.as_deref().map(|_| "HEAD"));
    let Some(current) = current else { return false };
    let Some(values) = values else { return true };
    let names = branch_names(&refs.refs);
    let single = single_filtered_branch(&BranchFilter::new(values, &names), &names);
    single.is_none_or(|single| single != "HEAD" && single != current)
}

/// `VcsLogUtil.getSingleFilteredBranch`: the one of the branches `names` that the filter lets through.
fn single_filtered_branch<'a>(filter: &BranchFilter, names: &'a HashSet<String>) -> Option<&'a str> {
    if !filter.has_branches() || !filter.revisions.is_empty() || !filter.ranges.is_empty() {
        return None;
    }
    let mut shown = names.iter().filter(|name| filter.matches(name));
    let single = shown.next()?;
    shown.next().is_none().then_some(single)
}

/// The only branch that `values` let through, or the end of their only range
/// (`CherryPickedCommitsHighlighter.getComparedBranchFromFilters`).
pub fn compared_branch(values: &[String], refs: &LogRefs) -> Option<String> {
    let names = branch_names(&refs.refs);
    let filter = BranchFilter::new(values, &names);
    let end_of_range = || if let [(_, end)] = filter.ranges.as_slice() { Some(end.clone()) } else { None };
    single_filtered_branch(&filter, &names).map(str::to_owned).or_else(end_of_range)
}

/// The branches the Branch filter offers (`VcsLogAggregatedStoredRefs.getBranches`): HEAD, the
/// local and the remote branches.
pub fn branch_names(refs: &[Ref]) -> HashSet<String> {
    std::iter::once("HEAD".to_owned()).chain(refs.iter().filter(|r| r.kind != RefKind::Tag).map(|r| r.name.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_patterns_and_exclusions() {
        let existing: HashSet<String> = ["main", "feature/a", "feature/b"].iter().map(|s| s.to_string()).collect();
        let filter = BranchFilter::new(&["feature/.*".into(), "-feature/b".into()], &existing);
        assert!(filter.matches("feature/a"));
        assert!(!filter.matches("feature/b"));
        assert!(!filter.matches("main"));
        let filter = BranchFilter::new(&["-main".into()], &existing);
        assert!(filter.matches("feature/a") && !filter.matches("main"));
        let filter = BranchFilter::new(&["main..feature/a".into()], &existing);
        assert_eq!(filter.ranges, vec![("main".to_owned(), "feature/a".to_owned())]);
    }

    #[test]
    fn one_branch_is_compared() {
        let named = |name: &str| jolt_git::Ref { name: name.into(), kind: RefKind::LocalBranch, target: String::new(), upstream: None };
        let refs = LogRefs { refs: vec![named("main"), named("fix/a"), named("fix/b")], ..Default::default() };
        let compared = |values: &[&str]| compared_branch(&values.iter().map(|value| value.to_string()).collect::<Vec<_>>(), &refs);
        assert_eq!(compared(&["fix/a"]).as_deref(), Some("fix/a"));
        assert_eq!(compared(&["main..fix/b"]).as_deref(), Some("fix/b"));
        assert_eq!(compared(&["fix/a", "fix/b"]), None);
        assert_eq!(compared(&["main..fix/a", "main..fix/b"]), None);
        assert_eq!(compared(&["fix/.*"]), None);
    }

    #[test]
    fn dates_are_exclusive() {
        let filter = DateFilter { after: Some(1000_000), before: None };
        assert!(!filter.matches(1000));
        assert!(filter.matches(1001));
    }
}
