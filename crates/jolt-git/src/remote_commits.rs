// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/push/GitPushDivergenceDetector.kt
// - plugins/git4idea/backend/src/branch/GitBranchIncomingOutgoingManager.java

//! Which commits a branch of a remote has that others lack: where it is by now, and fetching that branch alone.

use crate::{Error, Progress, Repository, Result};

impl Repository {
    /// `requestRemoteBranchHashes` of one branch: the commit that it is at on the remote now, none if the remote doesn't have
    /// it. Nobody is asked for a password. None at all once cancelled.
    pub fn remote_branch_commit(&self, remote: &str, branch: &str, progress: &Progress) -> Option<Result<Option<String>>> {
        let name = format!("refs/heads/{branch}");
        let mut command = self.git();
        command.args(["-c", "credential.interactive=never", "ls-remote", "--heads", remote, &name]);
        // An empty one keeps git from the others there are to ask with.
        command.env("GIT_ASKPASS", "").env_remove("SSH_ASKPASS").env("SSH_ASKPASS_REQUIRE", "never");
        let commit = self.read(&mut command, progress)?.map(|text| {
            let is_it = |line: &str| line.split_once('\t').filter(|(_, found)| *found == name).map(|(hash, _)| hash.to_owned());
            text.lines().find_map(is_it)
        });
        Some(commit)
    }

    /// `countLeftRight`: how many commits only `left` has, and how many only `right`.
    pub fn left_right_count(&self, left: &str, right: &str) -> Option<(usize, usize)> {
        let range = format!("{left}...{right}");
        let output = self.run(self.git().args(["rev-list", "--left-right", "--count", &range, "--"])).ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let (left, right) = text.trim().split_once('\t')?;
        Some((left.parse().ok()?, right.parse().ok()?))
    }

    /// `fetchTargetBlocking`: fetches a branch of a remote and nothing else. None once cancelled.
    pub fn fetch_branch(&self, remote: &str, branch: &str, progress: &Progress) -> Option<Result<()>> {
        let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let mut command = self.git();
        command.args(["fetch", remote, "--recurse-submodules=no", "--progress", &refspec]);
        Some(self.read(&mut command, progress)?.map(drop))
    }

    /// What a command that can be cancelled prints.
    fn read(&self, command: &mut std::process::Command, progress: &Progress) -> Option<Result<String>> {
        Some(match progress.output(command).transpose()? {
            Ok(output) if output.status.success() => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            Ok(output) => Err(Error(String::from_utf8_lossy(&output.stderr).trim().to_owned())),
            Err(error) => Err(Error(format!("cannot run git: {error}"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::tests::repository;

    fn git(folder: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git").arg("-C").arg(folder).args(args).output().expect("git runs");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn a_remote_tells_where_its_branch_is() {
        let (dir, repository) = repository();
        let commit = |message: &str| {
            git(dir.path(), &["commit", "-q", "--allow-empty", "-m", message]);
            repository.head().expect("a commit")
        };
        let first = commit("first");
        let remote = tempfile::tempdir().expect("a folder");
        git(remote.path(), &["init", "-q", "--bare"]);
        git(dir.path(), &["remote", "add", "origin", &remote.path().to_string_lossy()]);
        git(dir.path(), &["push", "-q", "origin", "HEAD:refs/heads/work", "HEAD:refs/heads/other/work"]);
        // Another commit there, which this repository didn't hear of.
        let theirs = commit("theirs");
        git(dir.path(), &["push", "-q", "origin", "HEAD:refs/heads/work"]);
        git(dir.path(), &["update-ref", "refs/remotes/origin/work", &first]);
        git(dir.path(), &["reset", "-q", "--hard", &first]);
        commit("ours");
        commit("ours too");

        let progress = Progress::default();
        let asked = |branch: &str| repository.remote_branch_commit("origin", branch, &progress).expect("not cancelled");
        assert_eq!(asked("work"), Ok(Some(theirs.clone())));
        assert_eq!(asked("other/work"), Ok(Some(first.clone())));
        assert_eq!(asked("gone"), Ok(None));
        assert!(repository.remote_branch_commit("nowhere", "work", &progress).expect("not cancelled").is_err());
        assert_eq!(repository.left_right_count("HEAD", &theirs), Some((2, 1)));
        assert_eq!(repository.left_right_count("HEAD", "nothing"), None);

        assert_eq!(repository.resolve("refs/remotes/origin/work"), Some(first));
        assert_eq!(repository.fetch_branch("origin", "work", &progress), Some(Ok(())));
        assert_eq!(repository.resolve("refs/remotes/origin/work"), Some(theirs));
        assert!(repository.fetch_branch("origin", "gone", &progress).expect("not cancelled").is_err());
        progress.cancel();
        assert_eq!(repository.fetch_branch("origin", "work", &progress), None);
    }
}
