//! How much there is to commit and to push, for a list of repositories.

use crate::{Repository, Result, parse_status};

/// What is only in a repository's folder and in its checked out branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    /// How many files git knows to have changed, as [`Repository::status`] lists them.
    pub changed: usize,
    /// How many commits the branch has that its upstream lacks. None without an upstream.
    pub to_push: usize,
}

impl Repository {
    /// Reads both with one run of git.
    pub fn pending(&self) -> Result<Pending> {
        let args = ["status", "--porcelain", "-z", "--branch", "--ahead-behind", "--untracked-files=no", "--ignored=no"];
        let output = self.run(&mut self.command(&args))?;
        let output = String::from_utf8_lossy(&output.stdout);
        let (head, records) = output.split_once('\0').unwrap_or((&output, ""));
        let status = self.collect_changes(self.without_worktrees(parse_status(records)?, self.root(), |record| &record.path))?;
        Ok(Pending { changed: status.changes.len(), to_push: ahead(head) })
    }
}

/// The commits that the upstream lacks, from "## main...origin/main [ahead 2, behind 1]". The name of a branch has no bracket.
pub(crate) fn ahead(head: &str) -> usize {
    let counts = head.rsplit_once(" [").and_then(|(_, counts)| counts.strip_suffix(']')).unwrap_or_default();
    counts.split(", ").find_map(|count| count.strip_prefix("ahead ")?.parse().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::tests::{git, repository};

    #[test]
    fn heads() {
        for (head, count) in [
            ("## main", 0),
            ("## main...origin/main", 0),
            ("## main...origin/main [ahead 2]", 2),
            ("## main...origin/main [ahead 12, behind 1]", 12),
            ("## main...origin/main [behind 3]", 0),
            ("## main...origin/main [gone]", 0),
            ("## No commits yet on main", 0),
            ("## HEAD (no branch)", 0),
        ] {
            assert_eq!(ahead(head), count, "{head}");
        }
    }

    #[test]
    fn counts_files_and_commits() {
        let (dir, repository) = repository();
        let (path, pending) = (dir.path(), || repository.pending().unwrap());
        assert_eq!(pending(), Pending::default());
        // An unversioned file isn't changed. One that is staged and then as it was in the last commit isn't either.
        std::fs::write(path.join("unversioned.txt"), "text\n").unwrap();
        let before = std::fs::read(path.join("b.txt")).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(path.join(name), "changed\n").unwrap();
            git(path, &["add", name]);
        }
        std::fs::write(path.join("b.txt"), before).unwrap();
        assert_eq!(pending(), Pending { changed: 1, to_push: 0 });
        assert_eq!(repository.status(false).unwrap().changes.len(), 1);

        git(path, &["branch", "upstream"]);
        git(path, &["branch", "--set-upstream-to=upstream"]);
        git(path, &["commit", "-q", "-m", "one"]);
        git(path, &["commit", "-q", "--allow-empty", "-m", "two"]);
        assert_eq!(pending(), Pending { changed: 1, to_push: 2 });
        git(path, &["checkout", "-q", "--detach"]);
        assert_eq!(pending(), Pending { changed: 1, to_push: 0 });
    }
}
