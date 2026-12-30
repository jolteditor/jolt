// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/DeepComparator.kt
// - plugins/git4idea/backend/src/branch/GitCompareUtil.kt

//! Which commits of a branch weren't cherry-picked to another.

use std::collections::{HashMap, HashSet};

use crate::git::Repository;
use jolt_git::Commit;

/// The commits of `branch` that `target` has neither itself nor picked (`getCommitsByIndexFast`).
pub(crate) async fn not_picked(repository: &Repository, branch: &str, target: &str) -> jolt_git::Result<HashSet<String>> {
    let commits = repository.commits_between(target, branch).await?;
    if commits.is_empty() {
        return Ok(HashSet::new());
    }
    let picked = picked(&commits, &repository.commits_between(branch, target).await?);
    Ok(commits.iter().map(|commit| &commit.hash).filter(|hash| !picked.contains(hash.as_str())).cloned().collect())
}

/// Those of the `source` commits that one of `target` is a pick of (`IndexDataGetter.match`).
fn picked<'a>(source: &'a [Commit], target: &[Commit]) -> HashSet<&'a str> {
    let mut by_author: HashMap<(&str, &str), Vec<&Commit>> = HashMap::new();
    for commit in source {
        by_author.entry(author(commit)).or_default().push(commit);
    }
    let mut picked = HashSet::new();
    for commit in target {
        let Some(of_author) = by_author.get(&author(commit)) else { continue };
        let of_time: Vec<&Commit> = of_author.iter().copied().filter(|source| source.author_time == commit.author_time).collect();
        if !of_time.is_empty() {
            picked.extend(sources_of(commit, &of_time, of_author));
        }
    }
    picked
}

fn author(commit: &Commit) -> (&str, &str) {
    (&commit.author, &commit.author_email)
}

/// What `commit` was picked from (`selectSourceCommits`): the commits of its author that it names, if one of them was written at
/// the same time; else the one written then whose message it has.
fn sources_of<'a>(commit: &Commit, of_time: &[&'a Commit], of_author: &[&'a Commit]) -> Vec<&'a str> {
    const SUFFIX: &str = "cherry picked from commit";
    let mut named: Vec<&str> = Vec::new();
    for line in commit.message.lines() {
        let Some(hashes) = line.find(SUFFIX).map(|at| &line[at + SUFFIX.len()..]) else { continue };
        let Some(end) = hashes.rfind(')') else { continue };
        for hash in hashes[..end].split([',', ' ', ';']).filter(|hash| !hash.is_empty()) {
            named.extend(of_author.iter().filter(|source| source.hash == hash).map(|source| source.hash.as_str()));
        }
        if of_time.iter().any(|source| named.contains(&source.hash.as_str())) {
            return named;
        }
    }
    let message = commit.message.trim_end();
    let having: Vec<&Commit> = of_time.iter().copied().filter(|source| message.contains(source.message.trim_end())).collect();
    let exact: Vec<&Commit> = having.iter().copied().filter(|source| source.message.trim_end().len() == message.len()).collect();
    match if exact.is_empty() { having.as_slice() } else { exact.as_slice() } {
        [source] => vec![&source.hash],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, author: &str, time: i64, message: &str) -> Commit {
        Commit {
            hash: hash.into(),
            parents: Vec::new(),
            author: author.into(),
            author_email: format!("{author}@example.com"),
            author_time: time,
            committer: author.into(),
            committer_email: String::new(),
            commit_time: 0,
            subject: message.lines().next().unwrap_or_default().into(),
            message: message.into(),
        }
    }

    #[test]
    fn finds_what_was_picked() {
        let source = [
            commit("a1", "ann", 1, "Fix it"),
            commit("a2", "ann", 2, "Write a test"),
            commit("a3", "ann", 3, "Say more"),
            commit("a4", "ann", 3, "Say more"),
            commit("b1", "bob", 5, "Tidy up"),
            commit("b2", "bob", 6, "Tidy more"),
        ];
        let picks = |target: &[Commit]| {
            let mut picked: Vec<&str> = picked(&source, target).into_iter().collect();
            picked.sort_unstable();
            picked.into_iter().map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(picks(&[commit("c1", "ann", 1, "Fix it")]), ["a1"]);
        assert_eq!(picks(&[commit("c1", "ann", 1, "Fix it\n\nWith more to say")]), ["a1"], "a message may go on");
        assert_eq!(picks(&[commit("c1", "ann", 1, "Fix something else")]), [""; 0]);
        assert_eq!(picks(&[commit("c1", "bob", 1, "Fix it")]), [""; 0], "another author");
        assert_eq!(picks(&[commit("c1", "ann", 3, "Say more")]), [""; 0], "it may be either");
        // Named ones count whatever their message, if the time is that of one of them.
        assert_eq!(picks(&[commit("c1", "ann", 3, "Other words\n\n(cherry picked from commit a3)")]), ["a3"]);
        assert_eq!(picks(&[commit("c1", "bob", 5, "Both\n\n(cherry picked from commit b1, b2)")]), ["b1", "b2"]);
        assert_eq!(picks(&[commit("c1", "bob", 5, "Both\n\n(cherry picked from commit a1)")]), [""; 0]);
    }
}
