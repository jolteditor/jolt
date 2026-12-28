// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogStorageExt.kt (iterateCommitsWithPrefix).

//! The commits that hashes written in a text stand for.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::process::Stdio;

use crate::{Error, LOG_ALL, Repository, Result};

/// The commits among the objects in what `git cat-file` prints, by what was asked for.
fn parse(asked: &[String], output: &str) -> HashMap<String, String> {
    let found = asked.iter().zip(output.lines()).filter_map(|(asked, line)| {
        let hash = line.strip_prefix("commit ")?;
        // It isn't one that a tag of that hash is for.
        hash.get(..asked.len()).filter(|start| start.eq_ignore_ascii_case(asked))?;
        Some((asked.clone(), hash.to_owned()))
    });
    found.collect()
}

impl Repository {
    /// The full hashes of those of `hashes`, whole or shortened, that are commits of the log, by how they are given. A short one that
    /// fits several objects isn't there.
    pub fn commits_by_hash(&self, hashes: &[String]) -> Result<HashMap<String, String>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let input: String = hashes.iter().map(|hash| format!("{hash}^{{commit}}\n")).collect();
        let mut command = self.git();
        command.args(["cat-file", "--batch-check=%(objecttype) %(objectname)"]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let error = |error: std::io::Error| Error(error.to_string());
        let mut child = command.spawn().map_err(error)?;
        let stdin = child.stdin.take();
        // Written beside reading what it answers, which could fill its pipe before all is asked.
        let writer = std::thread::spawn(move || stdin.map_or(Ok(()), |mut stdin| stdin.write_all(input.as_bytes())));
        let output = child.wait_with_output().map_err(error)?;
        let _ = writer.join();
        let mut commits = parse(hashes, &String::from_utf8_lossy(&output.stdout));
        if !commits.is_empty() {
            let unreachable = self.unreachable(commits.values())?;
            commits.retain(|_, hash| !unreachable.contains(hash));
        }
        Ok(commits)
    }

    /// Those that no reference leads to, with commits before them that none does either.
    fn unreachable<'a>(&self, hashes: impl Iterator<Item = &'a String>) -> Result<HashSet<String>> {
        let mut command = self.git();
        command.arg("rev-list").args(hashes).arg("--not").args(LOG_ALL).arg("--");
        let output = self.run(&mut command)?;
        Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_commits() {
        let asked = ["abc1234", "ABC1234", "0000000", "1111111", "2222222", "3333333"].map(str::to_owned);
        let full = "abc1234def";
        let output = format!(
            "commit {full}\ncommit {full}\n0000000^{{commit}} missing\n1111111^{{commit}} ambiguous\nblob 2222222\ncommit {full}\n"
        );
        let commits = parse(&asked, &output);
        assert_eq!(commits, HashMap::from([("abc1234".to_owned(), full.to_owned()), ("ABC1234".to_owned(), full.to_owned())]));
    }

    #[test]
    fn finds_the_commits_that_references_lead_to() {
        let dir = std::env::temp_dir().join(format!("jolt-git-hashes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            let output = std::process::Command::new("git").current_dir(&dir).args(who).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        let commit = |message: &str| {
            git(&["commit", "-q", "--allow-empty", "-m", message]);
            git(&["rev-parse", "HEAD"])
        };
        let (first, amended) = (commit("first"), commit("second"));
        git(&["commit", "-q", "--allow-empty", "--amend", "-m", "third"]);
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        let repository = Repository::discover(&dir).unwrap();
        let asked = [&first[..8], &first, &first[..7].to_uppercase(), &amended, &tree, "0123456789"].map(str::to_owned);
        let commits = repository.commits_by_hash(&asked).unwrap();
        let expected = asked[..3].iter().map(|asked| (asked.clone(), first.clone())).collect();
        assert_eq!(commits, expected);
        assert!(repository.commits_by_hash(&[]).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
