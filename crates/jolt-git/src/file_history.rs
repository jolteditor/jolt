// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/history/GitFileHistory.kt.

//! The history of a file, followed through its renames.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::{Commit, Repository, Result, literal};

/// A commit that changed a file, and the file's path in it, from the repository's root (`GitFileRevision`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRevision {
    pub commit: Commit,
    pub path: PathBuf,
}

impl Repository {
    /// The commits that changed the file at `path` in `revision`, the newest first (`GitFileHistory.load`): those of its path, up
    /// to the one that added it there, then those of the path it was renamed from. `git log --follow` leaves out merges.
    pub fn file_history(&self, path: &Path, revision: &str) -> Result<Vec<FileRevision>> {
        let relative = path.strip_prefix(self.root()).unwrap_or(path).to_path_buf();
        let mut revisions = Vec::new();
        let mut visited = HashSet::new();
        let mut starts = VecDeque::from([(revision.to_owned(), relative)]);
        while let Some((start, path)) = starts.pop_front() {
            let mut added = None;
            // `git.file.history.full`.
            for (commit, status) in self.log_of_path(&["--full-history", "--simplify-merges", &start], &path)? {
                if !visited.insert(commit.hash.clone()) {
                    continue;
                }
                added = status.starts_with('A').then(|| commit.hash.clone());
                revisions.push(FileRevision { commit, path: path.clone() });
                if added.is_some() {
                    break;
                }
            }
            if let Some(commit) = added {
                starts.extend(self.renamed_from(&commit, &path)?);
            }
        }
        Ok(revisions)
    }

    /// The commits that `git log` tells of a path, each with the letter of what it did to it.
    fn log_of_path(&self, arguments: &[&str], path: &Path) -> Result<Vec<(Commit, String)>> {
        let path = literal(path);
        let path = path.to_string_lossy();
        let arguments = [&["--name-status"], arguments, &["--", path.as_ref()]].concat();
        // The status follows the commit's own text, as a record of its own.
        let records = self.log_records(&arguments)?;
        let mut commits: Vec<(Commit, String)> = Vec::new();
        for record in records.split('\0') {
            let record = record.trim_start_matches('\n');
            match Commit::parse(record) {
                Some(commit) => commits.push((commit, String::new())),
                None => {
                    if let Some((_, status)) = commits.last_mut().filter(|(_, status)| status.is_empty()) {
                        *status = record.to_owned();
                    }
                }
            }
        }
        Ok(commits)
    }

    /// The parents of a commit that has a file which is renamed in it, with its path there (`getParentsAndPathsIfRename`).
    fn renamed_from(&self, commit: &str, path: &Path) -> Result<Vec<(String, PathBuf)>> {
        let mut command = self.git();
        command.args(["show", "-m", "-M", "--follow", "--name-status", "-z", "--format=%x01%P", commit, "--"]).arg(literal(path));
        let output = self.run(&mut command)?;
        let output = String::from_utf8_lossy(&output.stdout);
        // A record for each parent.
        let records: Vec<Vec<&str>> =
            output.split('\u{1}').skip(1).map(|record| record.split('\0').map(|field| field.trim_start_matches('\n')).collect()).collect();
        let parents = records.first().map(|record| record[0].split_whitespace().collect::<Vec<_>>()).unwrap_or_default();
        let renamed = parents.into_iter().zip(&records).filter_map(|(parent, record)| match record[1..] {
            [status, from, ..] if status.starts_with('R') => Some((parent.to_owned(), PathBuf::from(from))),
            _ => None,
        });
        Ok(renamed.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn follows_renames() {
        let dir = std::env::temp_dir().join(format!("jolt-file-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let config = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            let output = Command::new("git").current_dir(&dir).args(config).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        let commit = |name: &str, text: &str, message: &str| {
            std::fs::write(dir.join(name), text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", message]);
        };
        git(&["init", "-q", "-b", "main"]);
        commit("old name.txt", "one\ntwo\nthree\nfour\n", "first");
        commit("other.txt", "x\n", "another file");
        commit("old name.txt", "one\n2\nthree\nfour\n", "second\n\nwith a body");
        git(&["mv", "old name.txt", "new.txt"]);
        commit("new.txt", "one\n2\nthree\n4\n", "renamed");
        commit("new.txt", "one\n2\n3\n4\n", "last");
        // The old name's own later history isn't the file's.
        commit("old name.txt", "another\n", "the name again");

        let repository = Repository::discover(&dir).unwrap();
        let history = repository.file_history(&repository.root().join("new.txt"), "HEAD").unwrap();
        let told: Vec<_> = history.iter().map(|revision| (revision.commit.subject.as_str(), revision.path.to_str().unwrap())).collect();
        assert_eq!(told, [("last", "new.txt"), ("renamed", "new.txt"), ("second", "old name.txt"), ("first", "old name.txt")]);
        assert_eq!(history[2].commit.message, "second\n\nwith a body");
        std::fs::remove_dir_all(&dir).ok();
    }
}
