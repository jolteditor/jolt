// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/TopCommitsCache.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/AbstractDataGetter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/MiniDetailsGetter.kt

//! The commits whose messages, authors and dates are in memory: the last ones of the log, and those that were in view.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jolt_git::{Commit, CommitHash, Repository};

use crate::users::User;

/// How many others than the last ones are kept (`AbstractDataGetter`'s cache).
const MOST_KEPT: usize = 10_000;

/// Shared by all that have it.
#[derive(Clone, Default)]
pub struct KnownCommits(Arc<Mutex<Known>>);

#[derive(Default)]
struct Known {
    top: HashMap<CommitHash, Arc<Commit>>,
    others: HashMap<CommitHash, Arc<Commit>>,
    /// The hashes of the others, those read first at the front.
    order: VecDeque<CommitHash>,
}

fn by_hash(commits: Vec<Commit>) -> impl Iterator<Item = (CommitHash, Arc<Commit>)> {
    commits.into_iter().filter_map(|commit| Some((CommitHash::parse(&commit.hash)?, Arc::new(commit))))
}

impl KnownCommits {
    pub fn new(commits: Vec<Commit>) -> Self {
        let this = Self::default();
        this.set_top(commits);
        this
    }

    fn locked(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last commits of the log.
    pub fn set_top(&self, commits: Vec<Commit>) {
        self.locked().top = by_hash(commits).collect();
    }

    /// How many the last ones are.
    pub fn top_len(&self) -> usize {
        self.locked().top.len()
    }

    pub fn get(&self, hash: &CommitHash) -> Option<Arc<Commit>> {
        let known = self.locked();
        known.top.get(hash).or_else(|| known.others.get(hash)).cloned()
    }

    /// Reads those that aren't known, right now.
    pub fn read(&self, hashes: &[CommitHash], repository: Option<&Repository>) -> jolt_git::Result<()> {
        let missing: Vec<CommitHash> = hashes.iter().copied().filter(|hash| self.get(hash).is_none()).collect();
        match repository {
            Some(repository) if !missing.is_empty() => self.add(repository.commits_with(&missing)?),
            _ => {}
        }
        Ok(())
    }

    /// All of these, in the same order, the missing ones read right now. One that git doesn't have is empty but for its hash.
    pub fn read_all(&self, hashes: &[CommitHash], repository: &Repository) -> jolt_git::Result<Vec<Arc<Commit>>> {
        let mut commits: Vec<Option<Arc<Commit>>> = hashes.iter().map(|hash| self.get(hash)).collect();
        let missing: Vec<CommitHash> = hashes.iter().zip(&commits).filter(|(_, commit)| commit.is_none()).map(|(hash, _)| *hash).collect();
        if !missing.is_empty() {
            let read = repository.commits_with(&missing)?;
            // Not only by adding them: there may be more than it keeps.
            let read: HashMap<CommitHash, Arc<Commit>> = by_hash(read).collect();
            self.insert(read.iter().map(|(hash, commit)| (*hash, commit.clone())));
            for (hash, commit) in hashes.iter().zip(&mut commits).filter(|(_, commit)| commit.is_none()) {
                *commit = read.get(hash).cloned();
            }
        }
        let empty = |hash: &CommitHash| Arc::new(Commit { hash: hash.to_string(), ..Commit::default() });
        Ok(hashes.iter().zip(commits).map(|(hash, commit)| commit.unwrap_or_else(|| empty(hash))).collect())
    }

    /// Who committed them.
    pub fn committers(&self) -> HashSet<User> {
        let known = self.locked();
        known.top.values().chain(known.others.values()).map(|commit| User::new(&commit.committer, &commit.committer_email)).collect()
    }

    pub fn add(&self, commits: Vec<Commit>) {
        self.insert(by_hash(commits));
    }

    fn insert(&self, commits: impl Iterator<Item = (CommitHash, Arc<Commit>)>) {
        let mut known = self.locked();
        for (hash, commit) in commits {
            if known.others.insert(hash, commit).is_none() {
                known.order.push_back(hash);
            }
        }
        while known.order.len() > MOST_KEPT {
            if let Some(first) = known.order.pop_front() {
                known.others.remove(&first);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::hash;

    fn commits(numbers: std::ops::Range<usize>) -> Vec<Commit> {
        numbers.map(|number| Commit { hash: hash(number), subject: number.to_string(), ..Commit::default() }).collect()
    }

    fn of(number: usize) -> CommitHash {
        CommitHash::parse(&hash(number)).unwrap()
    }

    #[test]
    fn the_last_ones_stay_and_others_go() {
        let known = KnownCommits::new(commits(0..5));
        known.add(commits(100..100 + MOST_KEPT + 3));
        assert_eq!((known.get(&of(2)).unwrap().subject.as_str(), known.get(&of(6))), ("2", None));
        assert!(known.get(&of(102)).is_none() && known.get(&of(103)).is_some(), "the first ones are gone");
        known.add(commits(103..104));
        assert!(known.get(&of(104)).is_some(), "known already");
        known.set_top(commits(5..6));
        assert!(known.get(&of(2)).is_none() && known.get(&of(5)).is_some());
    }
}
