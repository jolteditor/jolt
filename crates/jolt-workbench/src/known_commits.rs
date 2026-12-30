// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/MiniDetailsGetter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/LoadingDetails.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/SequentialLimitedLifoExecutor.java

//! The commits of the log whose messages are still to be read.

use std::collections::HashSet;

use jolt_git::{Commit, CommitHash};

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

    fn of(number: usize) -> CommitHash {
        CommitHash::parse(&hash(number)).unwrap()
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
