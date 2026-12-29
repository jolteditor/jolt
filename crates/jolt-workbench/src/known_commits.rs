// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/TopCommitsCache.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/AbstractDataGetter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/MiniDetailsGetter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/LoadingDetails.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/SequentialLimitedLifoExecutor.java

//! The commits whose messages, authors and dates are in memory: the last ones of the log, and those that were in view.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jolt_git::{Commit, CommitHash, Repository};

use crate::log_filters::User;

/// How many others than the last ones are kept (`AbstractDataGetter`'s cache).
const MOST_KEPT: usize = 10_000;

/// Shared by all that have it.
#[derive(Clone, Default)]
pub(crate) struct KnownCommits(Arc<Mutex<Known>>);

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
    pub(crate) fn new(commits: Vec<Commit>) -> Self {
        let this = Self::default();
        this.set_top(commits);
        this
    }

    fn locked(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last commits of the log.
    pub(crate) fn set_top(&self, commits: Vec<Commit>) {
        self.locked().top = by_hash(commits).collect();
    }

    /// How many the last ones are.
    pub(crate) fn top_len(&self) -> usize {
        self.locked().top.len()
    }

    pub(crate) fn get(&self, hash: &CommitHash) -> Option<Arc<Commit>> {
        let known = self.locked();
        known.top.get(hash).or_else(|| known.others.get(hash)).cloned()
    }

    /// Reads those that aren't known, right now.
    pub(crate) fn read(&self, hashes: &[CommitHash], repository: Option<&Repository>) -> jolt_git::Result<()> {
        let missing: Vec<CommitHash> = hashes.iter().copied().filter(|hash| self.get(hash).is_none()).collect();
        match repository {
            Some(repository) if !missing.is_empty() => self.add(repository.commits_with(&missing)?),
            _ => {}
        }
        Ok(())
    }

    /// Who committed them.
    pub(crate) fn committers(&self) -> HashSet<User> {
        let known = self.locked();
        known.top.values().chain(known.others.values()).map(|commit| User::new(&commit.committer, &commit.committer_email)).collect()
    }

    pub(crate) fn add(&self, commits: Vec<Commit>) {
        let mut known = self.locked();
        for (hash, commit) in by_hash(commits) {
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

/// What stands for a commit until it is read (`LoadingDetailsImpl`).
pub(crate) fn placeholder(hash: &CommitHash) -> Commit {
    // CommonBundle `tree.node.loading`.
    Commit { hash: hash.to_string(), subject: "Loading\u{2026}".into(), author_time: -1, commit_time: -1, ..Commit::default() }
}

/// The commits still to be read, those asked for last first (`SequentialLimitedLifoExecutor`).
#[derive(Default)]
pub(crate) struct WaitingCommits {
    waiting: Vec<Vec<CommitHash>>,
    asked: HashSet<CommitHash>,
    is_reading: bool,
}

impl WaitingCommits {
    /// How many requests wait (`MiniDetailsGetter.MAX_LOADING_TASKS`).
    const MOST_WAITING: usize = 10;

    /// Asks for commits. Those asked for long ago may be forgotten: what still shows is asked for again.
    pub(crate) fn ask(&mut self, hashes: impl IntoIterator<Item = CommitHash>) {
        let hashes: Vec<CommitHash> = hashes.into_iter().filter(|hash| self.asked.insert(*hash)).collect();
        if hashes.is_empty() {
            return;
        }
        self.waiting.push(hashes);
        if self.waiting.len() > Self::MOST_WAITING {
            self.forget(&self.waiting[0].clone());
            self.waiting.remove(0);
        }
    }

    fn forget(&mut self, hashes: &[CommitHash]) {
        hashes.iter().for_each(|hash| {
            self.asked.remove(hash);
        });
    }

    /// The commits to read next, unless some are being read.
    pub(crate) fn next(&mut self) -> Option<Vec<CommitHash>> {
        let next = if self.is_reading { None } else { self.waiting.pop() };
        self.is_reading |= next.is_some();
        next
    }

    /// These were read, but for those that couldn't be: they aren't tried again before [`retry`](Self::retry).
    pub(crate) fn done(&mut self, hashes: &[CommitHash], is_known: impl Fn(&CommitHash) -> bool) {
        self.is_reading = false;
        self.forget(&hashes.iter().copied().filter(is_known).collect::<Vec<_>>());
    }

    /// The repository may have changed.
    pub(crate) fn retry(&mut self) {
        self.asked = self.waiting.iter().flatten().copied().collect();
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

    #[test]
    fn those_asked_for_last_are_read_first() {
        let mut waiting = WaitingCommits::default();
        waiting.ask([of(1), of(2)]);
        waiting.ask([of(2), of(3)]);
        assert_eq!(waiting.next(), Some(vec![of(3)]));
        assert_eq!(waiting.next(), None, "one after the other");
        waiting.ask([of(3)]);
        waiting.done(&[of(3)], |_| true);
        assert_eq!(waiting.next(), Some(vec![of(1), of(2)]));
        waiting.done(&[of(1), of(2)], |hash| *hash == of(1));
        assert_eq!(waiting.next(), None);
        waiting.ask([of(1), of(2)]);
        assert_eq!(waiting.next(), Some(vec![of(1)]), "the other one couldn't be read");
        waiting.done(&[of(1)], |_| true);
        waiting.retry();
        waiting.ask([of(2)]);
        assert_eq!(waiting.next(), Some(vec![of(2)]));
        waiting.done(&[of(2)], |_| true);
        for number in 0..WaitingCommits::MOST_WAITING + 1 {
            waiting.ask([of(number)]);
        }
        waiting.ask([of(0), of(1)]);
        assert_eq!(waiting.next(), Some(vec![of(0)]), "the first was forgotten and is asked for again");
    }
}
