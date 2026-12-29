// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/commands/GitImpl.java
// - plugins/git4idea/backend/src/commands/GitSimpleEventDetector.java
// - plugins/git4idea/backend/src/commands/GitMessageWithFilesDetector.java
// - plugins/git4idea/backend/src/commands/GitLocalChangesWouldBeOverwrittenDetector.java
// - plugins/git4idea/backend/src/commands/GitUntrackedFilesOverwrittenByOperationDetector.java
// - plugins/git4idea/shared/src/git4idea/reset/GitResetMode.java

//! Taking the work tree or the current branch to another commit, and reading from git's output which files are in the way.

use std::process::Output;

use crate::{Repository, UpdateFailure, console, mentions, update_outcome};

/// What `git checkout` takes the work tree to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkout {
    /// A branch, a tag or a commit.
    Reference(String),
    /// The commit of one, on no branch.
    Detached(String),
    /// A new branch at `start`, to which `reset` also takes a branch of that name that is there already.
    NewBranch { name: String, start: String, reset: bool },
}

/// `GitResetMode`: what becomes of the changes between the current branch's old and new commit, and of local ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    #[default]
    Mixed,
    Hard,
    Keep,
}

impl ResetMode {
    /// In the order of IntelliJ's constants.
    pub const ALL: [Self; 4] = [Self::Soft, Self::Mixed, Self::Hard, Self::Keep];

    /// Its name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Mixed => "mixed",
            Self::Hard => "hard",
            Self::Keep => "keep",
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// Files that an operation would overwrite, by their path from the repository's root, and how git put it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overwritten {
    pub files: Vec<String>,
    pub message: String,
}

const LOCAL_CHANGES: &str = "Your local changes to the following files would be overwritten by";
const UNTRACKED: &str = "The following untracked working tree files would be overwritten by";
/// What follows the files of either.
const END: [&str; 4] = [
    "commit your changes or stash them before",
    "Please move or remove them before",
    "Merge with strategy",
    "No merge strategy handled the merge",
];
/// `UNMERGED_PREVENTING_CHECKOUT`, `UNMERGED_PREVENTING_MERGE`.
const UNMERGED: [&str; 2] = ["you need to resolve your current index first", "is not possible because you have unmerged files"];

/// The files listed after the line with `start`, if there is one.
fn files_after(lines: &[&str], start: &str) -> Option<Vec<String>> {
    let first = lines.iter().position(|line| line.contains(start))? + 1;
    let listed: Vec<&str> = lines[first..]
        .iter()
        .take_while(|line| line.starts_with([' ', '\t']) && !END.iter().any(|end| line.contains(end)))
        .copied()
        .collect();
    // A merge may name all of them in one line that starts with two blanks.
    if let [line] = listed[..]
        && let Some(names) = line.strip_prefix("  ").filter(|names| !names.starts_with(' '))
    {
        return Some(names.split_whitespace().map(str::to_owned).collect());
    }
    Some(listed.into_iter().map(|line| line.trim().to_owned()).collect())
}

/// What git tells of files in the way of an operation.
pub(crate) fn overwritten(lines: &[&str], message: String) -> Result<String, UpdateFailure> {
    if let Some(files) = files_after(lines, LOCAL_CHANGES) {
        return Err(UpdateFailure::LocalChangesOverwritten(Overwritten { files, message }));
    }
    if let Some(files) = files_after(lines, UNTRACKED) {
        return Err(UpdateFailure::UntrackedOverwritten(Overwritten { files, message }));
    }
    Ok(message)
}

/// The same failure, or that conflicts have to be resolved first.
pub(crate) fn or_unmerged(result: Result<(), UpdateFailure>) -> Result<(), UpdateFailure> {
    result.map_err(|failure| match failure {
        UpdateFailure::Error(error) if mentions(&error, &UNMERGED) => UpdateFailure::Unmerged,
        failure => failure,
    })
}

/// `RESET_PATTERNS`: the file that a line says is in the way of a reset.
fn file_of_reset(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("Entry '")?;
    ["' not uptodate. Cannot merge", "' would be overwritten by merge"].iter().find_map(|end| rest.rfind(end).map(|at| &rest[..at]))
}

fn reset_outcome(output: std::io::Result<Output>) -> Result<(), UpdateFailure> {
    update_outcome(output, &[]).map_err(|failure| match failure {
        UpdateFailure::Error(message) => {
            let files: Vec<String> = message.lines().filter_map(file_of_reset).map(str::to_owned).collect();
            if files.is_empty() {
                UpdateFailure::Error(message)
            } else {
                UpdateFailure::LocalChangesOverwritten(Overwritten { files, message })
            }
        }
        failure => failure,
    })
}

impl Repository {
    /// `GitImpl.checkout`, over local changes if `force` is set.
    pub fn checkout(&self, target: &Checkout, force: bool) -> Result<(), UpdateFailure> {
        self.check_out(target, force, false)
    }

    /// The same for a branch that another worktree has checked out, too.
    pub fn checkout_shared(&self, target: &Checkout, force: bool) -> Result<(), UpdateFailure> {
        self.check_out(target, force, true)
    }

    fn check_out(&self, target: &Checkout, force: bool, shares: bool) -> Result<(), UpdateFailure> {
        let mut command = self.git();
        command.arg("checkout");
        if shares {
            command.arg("--ignore-other-worktrees");
        }
        if force {
            command.arg("--force");
        }
        match target {
            Checkout::Reference(reference) => command.arg(reference),
            Checkout::Detached(reference) => command.arg(format!("{reference}^0")),
            Checkout::NewBranch { name, start, reset } => command.args([if *reset { "-B" } else { "-b" }, name, start]),
        };
        or_unmerged(update_outcome(console::output(command.arg("--")), &[])).map_err(|failure| match failure {
            UpdateFailure::Error(message) => match crate::worktrees::in_use(&message) {
                Some((branch, folder)) => UpdateFailure::InUse { branch, folder, message },
                None => UpdateFailure::Error(message),
            },
            failure => failure,
        })
    }

    /// `GitImpl.reset`: takes the current branch to `commit`, or to where it is.
    pub fn reset_head(&self, mode: ResetMode, commit: &str) -> Result<(), UpdateFailure> {
        let mut command = self.git();
        command.args(["reset", &format!("--{}", mode.name())]);
        if !commit.trim().is_empty() {
            command.arg(commit.trim());
        }
        reset_outcome(console::output(&mut command))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use super::*;

    pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// A repository on `main` with "a.txt" and "b.txt"; the branch `other` changed "a.txt" and added "new.txt".
    pub(crate) fn repository() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.org"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(path, &["config", key, value]);
        }
        std::fs::write(path.join("a.txt"), "one\n").unwrap();
        std::fs::write(path.join("b.txt"), "one\n").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-q", "-m", "first"]);
        git(path, &["checkout", "-q", "-b", "other"]);
        std::fs::write(path.join("a.txt"), "other\n").unwrap();
        std::fs::write(path.join("new.txt"), "new\n").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-q", "-m", "second"]);
        git(path, &["checkout", "-q", "main"]);
        let repository = Repository::discover(path).unwrap();
        (dir, repository)
    }

    fn text(dir: &tempfile::TempDir, name: &str) -> String {
        std::fs::read_to_string(dir.path().join(name)).unwrap()
    }

    #[test]
    fn checks_out_branches_and_commits() {
        let (dir, repository) = repository();
        let reference = |name: &str| Checkout::Reference(name.to_owned());
        repository.checkout(&reference("other"), false).unwrap();
        assert_eq!(repository.current_branch().as_deref(), Some("other"));
        repository.checkout(&Checkout::Detached("main".to_owned()), false).unwrap();
        assert_eq!((repository.current_branch(), text(&dir, "a.txt")), (None, "one\n".to_owned()));
        let new = |name: &str, reset| Checkout::NewBranch { name: name.to_owned(), start: "other".to_owned(), reset };
        repository.checkout(&new("third", false), false).unwrap();
        assert_eq!((repository.current_branch().as_deref(), text(&dir, "a.txt").as_str()), (Some("third"), "other\n"));
        assert!(matches!(repository.checkout(&new("main", false), false), Err(UpdateFailure::Error(_))));
        repository.checkout(&new("main", true), false).unwrap();
        assert_eq!(git(dir.path(), &["rev-parse", "main"]), git(dir.path(), &["rev-parse", "other"]));
        // A name that a file has too is still a branch, and a file alone is none.
        git(dir.path(), &["branch", "b.txt"]);
        repository.checkout(&reference("b.txt"), false).unwrap();
        assert_eq!(repository.current_branch().as_deref(), Some("b.txt"));
        assert!(matches!(repository.checkout(&reference("a.txt"), false), Err(UpdateFailure::Error(_))));
    }

    #[test]
    fn tells_which_files_a_checkout_would_overwrite() {
        let (dir, repository) = repository();
        let other = Checkout::Reference("other".to_owned());
        std::fs::write(dir.path().join("a.txt"), "mine\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "mine\n").unwrap();
        let Err(UpdateFailure::LocalChangesOverwritten(blocked)) = repository.checkout(&other, false) else { panic!("not refused") };
        assert_eq!(blocked.files, ["a.txt"]);
        assert!(blocked.message.contains("would be overwritten by checkout"));
        git(dir.path(), &["checkout", "-q", "a.txt"]);
        std::fs::write(dir.path().join("new.txt"), "mine\n").unwrap();
        let Err(UpdateFailure::UntrackedOverwritten(blocked)) = repository.checkout(&other, false) else { panic!("not refused") };
        assert_eq!(blocked.files, ["new.txt"]);
        repository.checkout(&other, true).unwrap();
        assert_eq!((text(&dir, "new.txt").as_str(), text(&dir, "b.txt").as_str()), ("new\n", "one\n"));
    }

    #[test]
    fn a_checkout_waits_for_conflicts_to_be_resolved() {
        let (dir, repository) = repository();
        std::fs::write(dir.path().join("a.txt"), "main\n").unwrap();
        git(dir.path(), &["commit", "-q", "-a", "-m", "third"]);
        assert_eq!(repository.merge_branch("other", &[]), Err(UpdateFailure::Conflicts));
        assert_eq!(repository.checkout(&Checkout::Reference("other".to_owned()), false), Err(UpdateFailure::Unmerged));
        assert_eq!(repository.merge_branch("other", &[]), Err(UpdateFailure::Unmerged));
    }

    #[test]
    fn resets_the_current_branch() {
        let (dir, repository) = repository();
        let (first, second) = (git(dir.path(), &["rev-parse", "main"]), git(dir.path(), &["rev-parse", "other"]));
        repository.checkout(&Checkout::Reference("other".to_owned()), false).unwrap();
        let status = || git(dir.path(), &["status", "--porcelain"]);
        repository.reset_head(ResetMode::Soft, &first).unwrap();
        assert_eq!((repository.head().as_deref(), status().as_str()), (Some(first.as_str()), "M  a.txt\nA  new.txt"));
        repository.reset_head(ResetMode::Mixed, "").unwrap();
        assert_eq!(status(), "M a.txt\n?? new.txt");
        repository.reset_head(ResetMode::Hard, &second).unwrap();
        assert_eq!(status(), "");
        std::fs::write(dir.path().join("a.txt"), "mine\n").unwrap();
        let Err(UpdateFailure::LocalChangesOverwritten(blocked)) = repository.reset_head(ResetMode::Keep, &first) else {
            panic!("not refused")
        };
        assert_eq!(blocked.files, ["a.txt"]);
        assert!(matches!(repository.reset_head(ResetMode::Keep, "nothing"), Err(UpdateFailure::Error(_))));
        assert_eq!(ResetMode::of_name("keep"), Some(ResetMode::Keep));
    }

    #[test]
    fn reads_the_files_of_a_message() {
        let files = |text: &str| files_after(&text.lines().collect::<Vec<_>>(), LOCAL_CHANGES);
        let checkout = format!(
            "error: {LOCAL_CHANGES} checkout:\n\ta b.txt\n\tdir/c.txt\nPlease commit your changes or stash them before you switch branches."
        );
        assert_eq!(files(&checkout), Some(vec!["a b.txt".to_owned(), "dir/c.txt".to_owned()]));
        let merge = format!("error: {LOCAL_CHANGES} merge:\n  a.txt dir/c.txt\nMerge with strategy ort failed.");
        assert_eq!(files(&merge), Some(vec!["a.txt".to_owned(), "dir/c.txt".to_owned()]));
        assert_eq!(files("fatal: something else"), None);
    }
}
