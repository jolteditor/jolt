//! What git knows of all worktrees of a repository: their last commits, and which of them have nothing that the main branch lacks.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::{Error, Pending, Repository, RepositoryState, Result, Worktree, pending, run_with_input};

/// The last commits of a repository's worktrees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeCommits {
    /// The branch that others are merged into. None if that can't be told.
    pub main: Option<String>,
    /// By the worktrees' folders.
    pub last: HashMap<PathBuf, WorktreeCommit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeCommit {
    pub hash: String,
    /// The first line of its message.
    pub subject: String,
    /// Whether the main branch, here or on the remote, has it. Not for the main branch itself, and not while something is being merged
    /// or rebased. One that was squashed as it was merged isn't known to be.
    pub is_merged: bool,
}

/// Of `git for-each-ref` and `git log`: the hash, the message, and for a branch its name and upstream.
struct Tip<'a> {
    hash: &'a str,
    subject: &'a str,
    reference: &'a str,
    upstream: &'a str,
}

fn tip(line: &str) -> Option<Tip<'_>> {
    let mut fields = line.split('\x1f');
    let mut next = || fields.next();
    Some(Tip { hash: next()?, reference: next()?, upstream: next()?, subject: next()? })
}

impl Repository {
    /// Reads the last commits of `worktrees` with a few runs of git, however many there are.
    pub fn worktree_commits(&self, worktrees: &[Worktree]) -> Result<WorktreeCommits> {
        let format = "--format=%(objectname)%1f%(refname)%1f%(upstream)%1f%(contents:subject)";
        let listed = self.run(self.git().args(["for-each-ref", format, "refs/heads"]))?;
        let listed = String::from_utf8_lossy(&listed.stdout);
        let branches: HashMap<&str, Tip> =
            listed.lines().filter_map(tip).filter_map(|tip| Some((tip.reference.strip_prefix("refs/heads/")?, tip))).collect();

        // Without a branch: what is checked out.
        let heads: HashMap<&PathBuf, String> = worktrees
            .iter()
            .filter(|worktree| worktree.branch.is_none())
            .filter_map(|worktree| Some((&worktree.path, Self::locate(&worktree.path)?.written_head()?)))
            .collect();
        let shown = if heads.is_empty() {
            String::new()
        } else {
            let mut command = self.git();
            command.args(["log", "--no-walk", "--ignore-missing", "--format=%H%x1f%x1f%x1f%s", "--stdin"]);
            let input: String = heads.values().map(|hash| format!("{hash}\n")).collect();
            String::from_utf8_lossy(&Self::checked(run_with_input(&mut command, input)?)?.stdout).into_owned()
        };
        let detached: HashMap<&str, Tip> = shown.lines().filter_map(tip).map(|tip| (tip.hash, tip)).collect();

        let own = worktrees.iter().find(|worktree| worktree.is_main).and_then(|worktree| worktree.branch.clone());
        let main = self.default_branch().filter(|name| branches.contains_key(name.as_str()));
        let usual = || ["main", "master"].into_iter().find(|name| branches.contains_key(name)).map(str::to_owned);
        let main = main.or_else(usual).or(own).filter(|name| branches.contains_key(name.as_str()));

        let of = |worktree: &Worktree| match &worktree.branch {
            Some(branch) => branches.get(branch.as_str()),
            None => detached.get(heads.get(&worktree.path)?.as_str()),
        };
        let unmerged = match &main {
            Some(main) => {
                let upstream = branches.get(main.as_str()).map(|tip| tip.upstream).unwrap_or_default();
                let mut input: String = worktrees.iter().filter_map(of).map(|tip| format!("{}\n", tip.hash)).collect();
                input += &format!("^refs/heads/{main}\n^refs/remotes/origin/{main}\n");
                input.extend((!upstream.is_empty()).then(|| format!("^{upstream}\n")));
                // There may be no branch of the remote's.
                let mut command = self.git();
                let output = Self::checked(run_with_input(command.args(["rev-list", "--ignore-missing", "--stdin"]), input)?)?;
                String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect()
            }
            None => HashSet::new(),
        };
        let is_at_rest = |worktree: &Worktree| {
            Self::locate(&worktree.path)
                .is_some_and(|repository| matches!(repository.state(), RepositoryState::Normal | RepositoryState::Detached))
        };
        let last = worktrees.iter().filter_map(|worktree| {
            let tip = of(worktree)?;
            let is_merged = main.is_some() && worktree.branch != main && !unmerged.contains(tip.hash) && is_at_rest(worktree);
            Some((worktree.path.clone(), WorktreeCommit { hash: tip.hash.into(), subject: tip.subject.into(), is_merged }))
        });
        let last = last.collect();
        Ok(WorktreeCommits { main, last })
    }

    /// The commit that is checked out while no branch is, read without git.
    fn written_head(&self) -> Option<String> {
        let head = std::fs::read_to_string(self.git_dir.join("HEAD")).ok()?;
        let hash = head.trim();
        (!hash.is_empty() && hash.bytes().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_owned())
    }

    /// What there is to commit, new files too, and to push in one of the repository's worktrees. In one that is not trusted git runs
    /// nothing of its own.
    pub fn pending_in(&self, worktree: &Worktree, is_trusted: bool) -> Result<Pending> {
        let (head, records) = self.worktree_status(worktree, is_trusted)?;
        Ok(Pending { changed: records.len(), to_push: pending::ahead(&head) })
    }

    /// Deletes a worktree if nothing in it has changed and `commit` is still its last one. Whether it was.
    pub fn remove_unchanged_worktree(&self, worktree: &Worktree, commit: &str, is_trusted: bool) -> Result<bool> {
        let there = Self::locate(&worktree.path).filter(|there| there.root() == worktree.path);
        let there = there.ok_or_else(|| Error(format!("{} is not a worktree", worktree.path.display())))?;
        if there.head().as_deref() != Some(commit) || self.pending_in(worktree, is_trusted)?.changed > 0 {
            return Ok(false);
        }
        self.remove_worktree(&worktree.path).map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::checkout::tests::{git, repository};

    fn commit(folder: &Path, message: &str) {
        git(
            folder,
            &["-c", "user.name=A", "-c", "user.email=a@example.org", "commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", message],
        );
    }

    /// Each worktree by its folder's name, with its last commit and a mark if that is merged.
    fn told(repository: &Repository) -> (Option<String>, Vec<String>) {
        let worktrees = repository.worktrees();
        let commits = repository.worktree_commits(&worktrees).expect("git runs");
        let line = |worktree: &Worktree| {
            let name = worktree.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let commit = &commits.last[&worktree.path];
            format!("{name}: {}{}", commit.subject, if commit.is_merged { ", merged" } else { "" })
        };
        (commits.main, worktrees[1..].iter().map(line).collect())
    }

    #[test]
    fn tells_which_are_merged() {
        let (dir, repository) = repository();
        let side = tempfile::tempdir().unwrap();
        let folder = |name: &str| dunce::canonicalize(side.path()).unwrap().join(name);
        let add = |name: &str, args: &[&str]| {
            git(dir.path(), &[&["worktree", "add", "-q"], args, &[&folder(name).display().to_string()]].concat());
        };
        for name in ["done", "far", "open"] {
            add(name, &["-b", name]);
            commit(&folder(name), &format!("Work on {name}"));
        }
        add("loose", &["--detach"]);
        add("past", &["--detach"]);
        commit(&folder("loose"), "Without a branch");
        git(dir.path(), &["merge", "-q", "--ff-only", "done"]);
        // Its commit is only in the main branch of the remote.
        git(dir.path(), &["update-ref", "refs/remotes/origin/main", "far"]);
        let subject = git(dir.path(), &["log", "-1", "--format=%s", "HEAD~1"]);
        let expected = [
            "done: Work on done, merged".to_owned(),
            "far: Work on far, merged".to_owned(),
            "loose: Without a branch".to_owned(),
            "open: Work on open".to_owned(),
            format!("past: {subject}, merged"),
        ];
        assert_eq!(told(&repository), (Some("main".into()), expected.into()));

        // Neither the main branch nor one that is being merged into.
        git(dir.path(), &["checkout", "-q", "-b", "elsewhere"]);
        add("own", &[]);
        git(&folder("own"), &["checkout", "-q", "--ignore-other-worktrees", "main"]);
        std::fs::write(dir.path().join(".git/worktrees/done/MERGE_HEAD"), "").unwrap();
        let (_, lines) = told(&repository);
        assert!(lines.contains(&"own: Work on done".to_owned()) && lines.contains(&"done: Work on done".to_owned()), "{lines:?}");
    }

    #[test]
    fn a_repository_may_have_another_main_branch() {
        let (dir, repository) = repository();
        git(dir.path(), &["branch", "-q", "-m", "main", "trunk"]);
        assert_eq!(told(&repository), (Some("trunk".into()), Vec::new()));
        git(dir.path(), &["checkout", "-q", "--detach"]);
        assert_eq!(told(&repository).0, None);
        git(dir.path(), &["branch", "-q", "master"]);
        assert_eq!(told(&repository).0.as_deref(), Some("master"));
        git(dir.path(), &["update-ref", "refs/remotes/origin/trunk", "trunk"]);
        git(dir.path(), &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
        assert_eq!(told(&repository).0.as_deref(), Some("trunk"));
    }

    #[test]
    fn only_an_unchanged_one_is_deleted() {
        let (dir, repository) = repository();
        let side = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(side.path()).unwrap().join("side");
        git(dir.path(), &["worktree", "add", "-q", "-b", "side", &path.display().to_string()]);
        let worktree = repository.worktrees().pop().unwrap();
        let head = || Repository::locate(&path).and_then(|side| side.head()).unwrap();
        let delete = |commit: &str| [false, true].map(|is_trusted| repository.remove_unchanged_worktree(&worktree, commit, is_trusted));
        std::fs::write(path.join("new.txt"), "text").unwrap();
        for is_trusted in [false, true] {
            assert_eq!(repository.pending_in(&worktree, is_trusted), Ok(Pending { changed: 1, to_push: 0 }));
        }
        assert_eq!(delete(&head()), [Ok(false), Ok(false)]);
        std::fs::remove_file(path.join("new.txt")).unwrap();
        let before = head();
        commit(&path, "More");
        assert_eq!(delete(&before), [Ok(false), Ok(false)]);
        assert!(path.exists());
        assert_eq!(repository.remove_unchanged_worktree(&worktree, &head(), false), Ok(true));
        assert!(!path.exists() && repository.remove_unchanged_worktree(&worktree, &before, false).is_err());
    }
}
