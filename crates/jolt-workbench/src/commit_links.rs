// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/CommitPresentationUtil.java (replaceHashes, findHashes)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/links/CommitLinksProvider.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/links/VcsLinksRenderer.kt
// - plugins/git4idea/backend/src/log/GitLinkToCommitResolver.kt

//! The links in commits' messages: web addresses, hashes of other commits, and the prefixes that git gives to the commits that
//! are to be squashed into others.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use gpui::{App, BorrowAppContext as _, Global, SharedString};
use regex::Regex;

use crate::commit_table::CommitRows;

/// `CommitPresentationUtil.GO_TO_HASH`: what a link to a commit starts with.
const GO_TO_HASH: &str = "go-to-hash:";

/// `VcsLogUtil.GIT_HASH_REGEX`.
static HASH: LazyLock<Regex> = LazyLock::new(|| Regex::new("[a-fA-F0-9]{7,64}").expect("the pattern is right"));

/// `GitLinkToCommitResolver.prefixes`.
const PREFIXES: [&str; 3] = ["fixup!", "squash!", "amend!"];

/// `vcs.log.render.commit.links.process.chunk`: how many commits are searched at least for the one that a prefix is about.
const SEARCHED_COMMITS: usize = 50;

/// `GitLinkToCommitResolver.CACHE_MAX_SIZE`.
const MOST_KEPT: usize = 1000;

/// A part of a text that is a link, and where it leads.
pub(crate) type Link = (Range<usize>, SharedString);

fn link_to_commit(hash: &str) -> SharedString {
    format!("{GO_TO_HASH}{hash}").into()
}

/// The commit that a link leads to; none for a web address.
pub(crate) fn target_commit(link: &str) -> Option<&str> {
    link.strip_prefix(GO_TO_HASH)
}

/// The web addresses in a text (`IssueNavigationConfiguration.findIssueLinks`).
fn addresses(text: &str) -> impl Iterator<Item = Link> {
    jolt_editor::links_in(text).into_iter().map(|(range, address)| (range, address.into()))
}

/// The hashes in a text, some of which may be of commits, outside of its addresses.
fn hashes_in(text: &str) -> Vec<Range<usize>> {
    let addresses: Vec<Link> = addresses(text).collect();
    let ends = addresses.iter().map(|(range, _)| range.start).chain([text.len()]);
    let starts = std::iter::once(0).chain(addresses.iter().map(|(range, _)| range.end));
    let between = starts.zip(ends).map(|(start, end)| (start, &text[start..end]));
    between.flat_map(|(start, part)| HASH.find_iter(part).map(move |hash| start + hash.start()..start + hash.end())).collect()
}

/// The hashes in a commit's message (`findHashes`).
pub(crate) fn hashes(message: &str) -> HashSet<String> {
    hashes_in(message).into_iter().map(|range| message[range].to_owned()).collect()
}

/// The links in a text, in their order: its addresses, and the hashes that `commits` has a commit for.
pub(crate) fn links(text: &str, commits: &HashMap<String, String>) -> Vec<Link> {
    let to_commits = hashes_in(text).into_iter().filter_map(|range| {
        let link = link_to_commit(commits.get(&text[range.clone()])?);
        Some((range, link))
    });
    let mut links: Vec<Link> = addresses(text).chain(to_commits).collect();
    links.sort_by_key(|(range, _)| range.start);
    links
}

/// The links in a commit's subject as the table shows it, where hashes are none (`VcsLinksRenderer.appendTextWithLinks`).
pub(crate) fn subject_links(subject: &str, prefixes: &[Link]) -> Vec<Link> {
    let is_free = |link: &Link| !prefixes.iter().any(|(prefix, _)| prefix.start < link.0.end && link.0.start < prefix.end);
    let mut links: Vec<Link> = prefixes.iter().filter(|(range, _)| range.end <= subject.len()).cloned().collect();
    links.extend(addresses(subject).filter(is_free));
    links.sort_by_key(|(range, _)| range.start);
    links
}

/// The prefix that a subject starts with, and what comes after it.
fn split_prefix(subject: &str) -> Option<(&str, &str)> {
    let prefix = PREFIXES.into_iter().find(|prefix| subject.starts_with(prefix))?;
    let rest = subject[prefix.len()..].strip_prefix(' ')?;
    (!rest.trim().is_empty()).then_some((prefix, rest))
}

/// The prefixes in the subject of a row's commit that are about another one below it (`GitLinkToCommitResolver.resolveLinks`), among
/// as many as `depth` commits.
fn resolve(rows: &CommitRows, row: usize, depth: usize) -> Vec<Link> {
    let mut links = Vec::new();
    let commit = rows.commit(row);
    let (mut subject, mut offset) = (commit.subject.as_str(), 0);
    while let Some((prefix, rest)) = split_prefix(subject) {
        if let Some(target) = commit_below(rows, row, rest, depth) {
            links.push((offset..offset + prefix.len(), link_to_commit(&rows.hash(target).to_string())));
        }
        offset += prefix.len() + 1;
        subject = rest;
    }
    links
}

/// The first commit with this subject below `row` (`resolveHash`), before the first merge (`iterateCommits` with `DfsWalk`), and before
/// the first that isn't read.
fn commit_below(rows: &CommitRows, row: usize, subject: &str, depth: usize) -> Option<usize> {
    let mut seen = HashSet::from([row]);
    let mut path = vec![row];
    let mut at = row;
    loop {
        let commit = rows.known_commit(at)?;
        if seen.len() > depth.min(rows.len()) || commit.parents.len() > 1 {
            return None;
        }
        if commit.subject == subject {
            return Some(at);
        }
        at = loop {
            let next = rows.parent_rows(*path.last()?).find(|parent| !seen.contains(parent));
            match next {
                Some(next) => break next,
                None => path.pop(),
            };
        };
        seen.insert(at);
        path.push(at);
    }
}

/// The prefixes found so far that are links, by their commit (`GitLinkToCommitResolver.prefixesCache`). They stay when what they
/// lead to is filtered out.
#[derive(Default)]
pub(crate) struct PrefixLinks(HashMap<String, Arc<[Link]>>);

impl Global for PrefixLinks {}

impl PrefixLinks {
    pub(crate) fn of(hash: &str, cx: &App) -> Arc<[Link]> {
        cx.try_global::<Self>().and_then(|links| links.0.get(hash)).cloned().unwrap_or_default()
    }

    /// Looks for those of the rows in view (`submitResolveLinks`).
    pub(crate) fn find(rows: &CommitRows, visible: Range<usize>, cx: &mut App) {
        let depth = visible.len().max(SEARCHED_COMMITS);
        let is_known = |hash: &str| cx.try_global::<Self>().is_some_and(|links| links.0.contains_key(hash));
        let found: Vec<(String, Arc<[Link]>)> = visible
            .filter_map(|row| Some((row, rows.known_commit(row)?)))
            .filter(|(_, commit)| split_prefix(&commit.subject).is_some() && !is_known(&commit.hash))
            .map(|(row, commit)| (commit.hash.clone(), resolve(rows, row, depth).into()))
            .filter(|(_, links): &(_, Arc<[Link]>)| !links.is_empty())
            .collect();
        if found.is_empty() {
            return;
        }
        cx.update_default_global::<Self, _>(|links, _| {
            if links.0.len() + found.len() > MOST_KEPT {
                links.0.clear();
            }
            links.0.extend(found);
        });
    }
}

#[cfg(test)]
mod tests {
    use jolt_git::Commit;

    use super::*;
    use crate::known_commits::KnownCommits;
    use crate::permanent_graph::{GraphBuilder, GraphKind};
    use crate::test_support::hash;

    /// Commits, newest first, by their subject and the rows of their parents, each with its row for its hash.
    fn commits(commits: &[(&str, &[usize])]) -> Vec<Commit> {
        let commit = |(row, (subject, parents)): (usize, &(&str, &[usize]))| Commit {
            hash: hash(row),
            parents: parents.iter().map(|row| hash(*row)).collect(),
            subject: subject.to_string(),
            message: subject.to_string(),
            ..Commit::default()
        };
        commits.iter().enumerate().map(commit).collect()
    }

    fn rows(told: &[(&str, &[usize])]) -> CommitRows {
        shown(&commits(told), commits(told))
    }

    fn shown(graph: &[Commit], known: Vec<Commit>) -> CommitRows {
        let graph = Arc::new(GraphBuilder::of_commits(graph).finish(&Default::default()));
        graph.visible_rows(None, &KnownCommits::new(known), &Default::default(), GraphKind::Fixed, true)
    }

    /// The links in a row's subject, by the rows of the commits that they lead to.
    fn found(rows: &CommitRows, row: usize) -> Vec<(Range<usize>, usize)> {
        let target = |link: &SharedString| rows.row_of(target_commit(link).unwrap()).unwrap();
        resolve(rows, row, SEARCHED_COMMITS).into_iter().map(|(range, link)| (range, target(&link))).collect()
    }

    #[test]
    fn prefixes_lead_to_their_commits() {
        let rows = rows(&[
            ("fixup! squash! add file 1", &[1]),
            ("fixup! fixup! add file 1", &[2]),
            ("fixup! add file 1", &[3]),
            ("add file 1", &[4]),
            ("fixup! add file 1", &[5]),
            ("fixup! ", &[]),
        ]);
        assert_eq!(found(&rows, 2), [(0..6, 3)]);
        assert_eq!(found(&rows, 1), [(0..6, 2), (7..13, 3)]);
        assert_eq!(found(&rows, 0), [(7..14, 3)], "no commit has the rest after the first");
        assert_eq!(found(&rows, 4), [], "what it is about isn't below it");
        assert_eq!(found(&rows, 5), []);
        assert_eq!(resolve(&rows, 1, 2), [(0..6, link_to_commit(&hash(2)))], "the other is too far");
    }

    #[test]
    fn a_merge_ends_the_search() {
        let merged = rows(&[("fixup! one", &[1]), ("Merge", &[2, 3]), ("one", &[]), ("two", &[])]);
        assert_eq!(found(&merged, 0), []);
        let told: &[(&str, &[usize])] = &[("fixup! one", &[1, 2]), ("two", &[]), ("one", &[])];
        // Its row has two edges down where commits between are hidden, but the commit isn't a merge.
        let mut known = commits(told);
        known[0].parents.truncate(1);
        assert_eq!(found(&shown(&commits(told), known.clone()), 0), [(0..6, 2)]);
        known.remove(1);
        assert_eq!(found(&shown(&commits(told), known), 0), [], "a commit on the way isn't read yet");
    }

    #[test]
    fn hashes_outside_of_addresses_are_links() {
        let text = "See 9a9b925, 9A9B925438 and https://example.org/9a9b925 or x9a9b925y, not 9a9b92.";
        let commits = HashMap::from([("9a9b925".to_owned(), "full".to_owned())]);
        assert_eq!(hashes(text), HashSet::from(["9a9b925", "9A9B925438"].map(str::to_owned)));
        let links: Vec<(&str, String)> =
            links(text, &commits).iter().map(|(range, link)| (&text[range.clone()], link.to_string())).collect();
        let expected = [
            ("9a9b925", "go-to-hash:full"),
            ("https://example.org/9a9b925", "https://example.org/9a9b925"),
            ("9a9b925", "go-to-hash:full"),
        ];
        assert_eq!(links, expected.map(|(text, link)| (text, link.to_owned())));
    }

    #[test]
    fn a_subject_has_prefixes_and_addresses() {
        let prefixes = [(0..6, link_to_commit("a")), (90..96, link_to_commit("b"))];
        let links = subject_links("fixup! see www.example.com 9a9b925", &prefixes);
        assert_eq!(links, [(0..6, link_to_commit("a")), (11..26, "http://www.example.com".into())]);
    }
}
