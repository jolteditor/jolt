// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/history/GitFileHistory.kt
// - plugins/git4idea/backend/src/history/GitLogHistoryHandler.kt

//! The history of a file, followed through its renames.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::{Commit, LOG_ALL, Repository, Result, literal};

/// A commit that changed a file, and the file's path in it, from the repository's root (`GitFileRevision`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRevision {
    pub commit: Commit,
    pub path: PathBuf,
    /// Whether the commit deleted it.
    pub is_deleted: bool,
}

impl Repository {
    /// The commits that changed the file at `path` in `revision`, the newest first (`GitFileHistory.load`): those of its path, up
    /// to the one that added it there, then those of the path it was renamed from. `git log --follow` leaves out merges.
    pub fn file_history(&self, path: &Path, revision: &str) -> Result<Vec<FileRevision>> {
        self.load_history(path, &[revision.to_owned()], false, None)
    }

    /// The same as far back as the path goes, over the times it was added again (`GitLogHistoryHandler.collectHistory`), from
    /// `starts`: revisions, or arguments of `git log` that stand for several. No more than `limit` of each name it had.
    pub fn full_file_history(&self, path: &Path, starts: &[String], limit: Option<usize>) -> Result<Vec<FileRevision>> {
        self.load_history(path, starts, true, limit)
    }

    /// The last `count` commits that changed a path, renames not followed (`GitLogHistoryHandler.getHistoryFast`).
    pub fn recent_file_history(&self, path: &Path, starts: &[String], count: usize) -> Result<Vec<FileRevision>> {
        let path = self.path_from_root(path);
        let count = format!("--max-count={count}");
        let arguments: Vec<&str> = std::iter::once(count.as_str()).chain(starts.iter().map(String::as_str)).collect();
        let commits = self.log_of_path(&arguments, &path)?;
        Ok(commits.into_iter().map(|(commit, status)| FileRevision::new(commit, &path, &status)).collect())
    }

    /// Every commit's hash and its parents', a line each, in the order of [`Repository::log`].
    pub fn commit_graph(&self) -> Result<String> {
        let mut command = self.git();
        command.args(["log", "--format=%H %P", "--date-order"]).args(LOG_ALL);
        self.run(&mut command).map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn path_from_root(&self, path: &Path) -> PathBuf {
        path.strip_prefix(self.root()).unwrap_or(path).to_path_buf()
    }

    fn load_history(&self, path: &Path, starts: &[String], is_full: bool, limit: Option<usize>) -> Result<Vec<FileRevision>> {
        let limit = limit.map(|limit| format!("--max-count={limit}"));
        let mut revisions = Vec::new();
        let mut visited = HashSet::new();
        let mut starts = VecDeque::from([(starts.to_vec(), self.path_from_root(path))]);
        while let Some((start, path)) = starts.pop_front() {
            let mut added = Vec::new();
            // `git.file.history.full`.
            let arguments = ["--full-history", "--simplify-merges"].into_iter().chain(start.iter().chain(&limit).map(String::as_str));
            for (commit, status) in self.log_of_path(&arguments.collect::<Vec<_>>(), &path)? {
                if !visited.insert(commit.hash.clone()) {
                    continue;
                }
                let is_added = status.starts_with('A');
                if is_added {
                    added.push(commit.hash.clone());
                }
                revisions.push(FileRevision::new(commit, &path, &status));
                if is_added && !is_full {
                    break;
                }
            }
            for commit in added {
                let renamed = self.renamed_from(&commit, &path, is_full)?;
                starts.extend(renamed.into_iter().map(|(parent, path)| (vec![parent], path)));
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
    fn renamed_from(&self, commit: &str, path: &Path, is_full: bool) -> Result<Vec<(String, PathBuf)>> {
        let mut command = self.git();
        command.args(["show", "-m", "-M", "--follow", "--name-status", "-z", "--format=%x01%P", commit, "--"]).arg(literal(path));
        let output = self.run(&mut command)?;
        let output = String::from_utf8_lossy(&output.stdout);
        // A record for each parent.
        let records: Vec<Vec<&str>> =
            output.split('\u{1}').skip(1).map(|record| record.split('\0').map(|field| field.trim_start_matches('\n')).collect()).collect();
        let parents = records.first().map(|record| record[0].split_whitespace().collect::<Vec<_>>()).unwrap_or_default();
        let renamed = parents.iter().zip(&records).filter_map(|(parent, record)| match record[1..] {
            [status, from, ..] if status.starts_with('R') => Some(((*parent).to_owned(), PathBuf::from(from))),
            _ => None,
        });
        let mut renamed: Vec<_> = renamed.collect();
        // `git show` leaves out a parent the file didn't change against.
        for parent in parents.iter().skip(records.len()).filter(|_| is_full) {
            renamed.extend(self.renamed_between(parent, commit, path)?.map(|from| ((*parent).to_owned(), from)));
        }
        Ok(renamed)
    }

    /// The path that `path` in `after` had in `before`, when it was renamed between them (`GitLogHistoryHandler.getRename`).
    fn renamed_between(&self, before: &str, after: &str, path: &Path) -> Result<Option<PathBuf>> {
        let mut command = self.git();
        command.args(["diff", "-M", "--diff-filter=R", "--name-status", "-z", "--follow"]);
        command.arg(format!("{before}..{after}")).arg("--").arg(literal(path));
        let output = self.run(&mut command)?;
        let output = String::from_utf8_lossy(&output.stdout);
        Ok(output.split('\0').nth(1).filter(|from| !from.is_empty()).map(PathBuf::from))
    }
}

impl FileRevision {
    fn new(commit: Commit, path: &Path, status: &str) -> Self {
        Self { commit, path: path.to_path_buf(), is_deleted: status.starts_with('D') }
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

        // Taken away and added again: the whole history has both.
        git(&["rm", "-q", "new.txt"]);
        git(&["commit", "-q", "-m", "gone"]);
        commit("new.txt", "something else\n", "back");
        let head = ["HEAD".to_owned()];
        let told = |history: &[FileRevision]| -> Vec<(String, bool)> {
            history.iter().map(|revision| (revision.commit.subject.clone(), revision.is_deleted)).collect()
        };
        let path = repository.root().join("new.txt");
        assert_eq!(told(&repository.file_history(&path, "HEAD").unwrap()), [("back".to_owned(), false)]);
        let all = ["back", "gone", "last", "renamed", "second", "first"].map(|subject| (subject.to_owned(), subject == "gone"));
        assert_eq!(told(&repository.full_file_history(&path, &head, None).unwrap()), all);
        assert_eq!(told(&repository.recent_file_history(&path, &head, 2).unwrap()), all[..2]);
        let graph = repository.commit_graph().unwrap();
        let lines: Vec<&str> = graph.lines().collect();
        assert_eq!(lines.len(), 8);
        assert!(lines[0].split(' ').nth(1) == lines[1].split(' ').next());
        std::fs::remove_dir_all(&dir).ok();
    }
}
