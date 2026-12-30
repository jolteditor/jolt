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
use jolt_git::CommitHash;
use jolt_vcs_log::LogRow;
use regex::Regex;

/// `CommitPresentationUtil.GO_TO_HASH`: what a link to a commit starts with.
const GO_TO_HASH: &str = "go-to-hash:";

/// `VcsLogUtil.GIT_HASH_REGEX`.
static HASH: LazyLock<Regex> = LazyLock::new(|| Regex::new("[a-fA-F0-9]{7,64}").expect("the pattern is right"));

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

/// The prefixes found so far that are links, by their commit (`GitLinkToCommitResolver.prefixesCache`). They stay when what they
/// lead to is filtered out.
#[derive(Default)]
pub(crate) struct PrefixLinks(HashMap<String, Arc<[Link]>>);

impl Global for PrefixLinks {}

impl PrefixLinks {
    pub(crate) fn of(hash: &str, cx: &App) -> Arc<[Link]> {
        cx.try_global::<Self>().and_then(|links| links.0.get(hash)).cloned().unwrap_or_default()
    }

    /// Keeps what the worker found in these rows (`submitResolveLinks`).
    pub(crate) fn add<'a>(rows: impl IntoIterator<Item = &'a LogRow>, cx: &mut App) {
        let is_known = |hash: &str| cx.try_global::<Self>().is_some_and(|links| links.0.contains_key(hash));
        let to_commit = |(range, hash): &(Range<usize>, CommitHash)| (range.clone(), link_to_commit(&hash.to_string()));
        let found: Vec<(String, Arc<[Link]>)> = rows
            .into_iter()
            .filter(|row| !row.links.is_empty())
            .map(|row| (row.commit.hash.to_string(), row.links.iter().map(to_commit).collect()))
            .filter(|(hash, _)| !is_known(hash))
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
    use super::*;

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
