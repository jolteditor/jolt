// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/shared/src/git4idea/GitWorkingTree.kt
// - plugins/git4idea/backend/src/workingTrees/GitWorktreeListParser.kt
// - plugins/git4idea/backend/src/commands/GitImpl.java (createWorkingTree)
// - plugins/git4idea/backend/src/commands/GitBranchAlreadyCheckedOutInOtherWorktreeDetector.kt

//! The worktrees of a repository. IntelliJ asks git for them (`git worktree list`). Here they are read from the repository's files,
//! so that they can be told of a project that isn't open or isn't trusted, where no git command may run.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::{Error, Progress, Repository, StatusRecord, git_in};

/// A folder that has a branch of the repository checked out (`GitWorkingTree`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// None while no branch is checked out, but a commit.
    pub branch: Option<String>,
    /// That commit, shortened.
    pub detached_at: Option<String>,
    /// Whether it is the repository's own folder, not one that `git worktree add` made.
    pub is_main: bool,
    /// Locked ones are kept while their folder isn't there, as on a drive that isn't connected, and can't be moved or deleted.
    pub is_locked: bool,
    /// The folder is gone, and `git worktree prune` would forget it.
    pub is_prunable: bool,
}

/// A worktree beside a repository's own folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedWorktree {
    /// The folder with what it shares with the repository's other worktrees ([`Repository::common_dir`]); none for a folder that only
    /// claims to be a worktree of a repository.
    pub shared: Option<PathBuf>,
}

/// A worktree that is to be made (`GitWorktreeCreationRequest`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewWorktree {
    pub folder: PathBuf,
    /// The name of the branch, or a tag's with `refs/tags/`, that it has checked out. For a new branch, the whole name of what that
    /// starts from: git takes a tag before a branch of the same name.
    pub from: String,
    /// The name of a new branch.
    pub branch: Option<String>,
    /// Whether what is checked out may name programs that git then runs.
    pub is_trusted: bool,
}

/// What a worktree has that is nowhere else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OnlyThere {
    /// Files with changes, and new ones that git doesn't ignore.
    pub files: usize,
    /// Commits that no other branch, remote branch or tag has.
    pub commits: usize,
}

/// Why git didn't make a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeFailure {
    /// Another worktree has the branch checked out (`GitBranchAlreadyCheckedOutInOtherWorktreeDetector`).
    InUse {
        branch: String,
        folder: PathBuf,
        error: Error,
    },
    Other(Error),
}

impl LinkedWorktree {
    /// The worktree whose top folder is `folder`.
    pub fn at(folder: &Path) -> Option<Self> {
        // The repository itself has a folder there. A submodule has a file too, which leads to a repository of its own.
        if !folder.join(".git").is_file() {
            return None;
        }
        let repository = Repository::locate(folder).filter(|repository| repository.root == folder)?;
        if repository.git_dir.is_dir() && !repository.git_dir.join("commondir").exists() {
            return None;
        }
        // Anyone can write a file that names a repository. That has to know the worktree too.
        let is_known = checked_out_at(&repository.git_dir).is_some_and(|known| real(&known) == real(folder));
        Some(Self { shared: is_known.then(|| real(&repository.common_dir())) })
    }

    /// The own folder of the repository that the project in `folder` is another worktree of.
    pub fn main_of(folder: &Path) -> Option<PathBuf> {
        Self::at(folder)?.main_folder()
    }

    /// The repository's own folder. A bare repository has none.
    pub fn main_folder(&self) -> Option<PathBuf> {
        Some(real(&main_folder(self.shared.as_ref()?)?))
    }
}

impl Repository {
    /// The folder with what all worktrees share: the branches, the settings, the stashes (`GitRepositoryFiles.getCommonGitDir`).
    pub fn common_dir(&self) -> PathBuf {
        let shared = line_of(&self.git_dir.join("commondir")).map(|shared| normal(&self.git_dir.join(shared)));
        shared.unwrap_or_else(|| self.git_dir.clone())
    }

    /// The repository's worktrees, its own folder first and the others by their paths, as git lists them.
    pub fn worktrees(&self) -> Vec<Worktree> {
        let common = self.common_dir();
        let main = main_folder(&common).map(|path| worktree(real(&path), common.clone(), true));
        let folders = std::fs::read_dir(common.join("worktrees")).into_iter().flatten().flatten();
        let mut linked: Vec<_> = folders
            .filter_map(|folder| Some((checked_out_at(&folder.path())?, folder.path())))
            .map(|(path, git_dir)| {
                let mut worktree = worktree(real(&path), git_dir.clone(), false);
                worktree.is_locked = git_dir.join("locked").exists();
                worktree.is_prunable = !worktree.is_locked && !path.join(".git").exists();
                worktree
            })
            .collect();
        linked.sort_by(|a, b| a.path.cmp(&b.path));
        main.into_iter().chain(linked).collect()
    }

    /// The folders of other worktrees that are inside `folder`, where agents make them.
    pub fn worktrees_inside(&self, folder: &Path) -> Vec<PathBuf> {
        let folders = std::fs::read_dir(self.common_dir().join("worktrees")).into_iter().flatten().flatten();
        let made = folders.filter_map(|made| checked_out_at(&made.path())).filter(|path| path.join(".git").exists());
        made.map(|path| real(&path)).filter(|path| path != folder && path.starts_with(folder)).collect()
    }

    /// Takes out what stands for another worktree in the folder `root`: git tells of it as of any repository that isn't tracked.
    pub(crate) fn without_worktrees<T>(&self, mut listed: Vec<T>, root: &Path, path: impl Fn(&T) -> &Path) -> Vec<T> {
        let is_folder = |one: &T| path(one).as_os_str().as_encoded_bytes().ends_with(b"/");
        if listed.iter().any(is_folder) {
            let inside = self.worktrees_inside(root);
            listed.retain(|one| !is_folder(one) || !inside.contains(&root.join(path(one))));
        }
        listed
    }

    /// When files were last checked out, added or committed.
    pub fn last_used(&self) -> Option<SystemTime> {
        let modified = |name| std::fs::metadata(self.git_dir.join(name)).and_then(|file| file.modified()).ok();
        ["index", "HEAD", "logs/HEAD"].into_iter().filter_map(modified).max()
    }

    /// `git worktree add`. None if it was cancelled, which takes away what it had made: the folder and the new branch. `force` checks out a branch that another
    /// worktree has.
    pub fn add_worktree(&self, new: &NewWorktree, force: bool, progress: &Progress) -> Option<Result<(), WorktreeFailure>> {
        let mut command = self.git();
        if !new.is_trusted {
            command.args(self.without_programs());
        }
        command.args(["worktree", "add"]);
        command.args(force.then_some("--force"));
        if let Some(branch) = &new.branch {
            command.args(["-b", branch]);
        }
        command.arg(&new.folder).arg(&new.from);
        let has_branch = |branch: &str| self.run(self.git().args(["show-ref", "-q", "--verify", &format!("refs/heads/{branch}")])).is_ok();
        let was_there = (new.folder.exists(), new.branch.as_deref().is_some_and(has_branch));
        let failed = |error: Error| match in_use(&error.0) {
            Some((branch, folder)) => WorktreeFailure::InUse { branch, folder, error },
            None => WorktreeFailure::Other(error),
        };
        match progress.output(&mut command) {
            Ok(Some(output)) => Some(Self::checked(output).map(drop).map_err(failed)),
            Ok(None) => {
                // Git takes the folder away as it is stopped, but not in Windows.
                if !was_there.0 && new.folder.exists() {
                    self.run(self.git().args(["worktree", "remove", "--force"]).arg(&new.folder)).ok();
                }
                if let Some(branch) = new.branch.as_deref().filter(|branch| !was_there.1 && has_branch(branch)) {
                    self.run(self.git().args(["branch", "-q", "-D", branch])).ok();
                }
                None
            }
            Err(error) => Some(Err(failed(Error(format!("cannot run git: {error}"))))),
        }
    }

    /// `git worktree remove` with the changes in it (`GitImpl.deleteWorkingTree`).
    pub fn remove_worktree(&self, folder: &Path) -> Result<(), Error> {
        self.run(self.git().args(["worktree", "remove"]).arg(folder).arg("--force")).map(drop)
    }

    /// The other worktrees that have `branch` checked out, of which there are two only if the user wanted that.
    pub fn other_worktrees_with(&self, branch: &str) -> Vec<PathBuf> {
        let has = |worktree: &Worktree| worktree.path != self.root() && worktree.branch.as_deref() == Some(branch);
        self.worktrees().into_iter().filter(has).map(|worktree| worktree.path).collect()
    }

    /// `updateBranchInOtherWorktree`: fast-forwards the branch that the worktree in `folder` has checked out to the remote one, there.
    pub fn update_worktree(&self, folder: &Path, remote: &str, remote_branch: &str, is_trusted: bool) -> Result<(), Error> {
        let git = || {
            let mut command = git_in(folder);
            if !is_trusted {
                command.args(self.without_programs());
            }
            command
        };
        self.run(git().args(["fetch", remote, remote_branch]))?;
        self.run(git().args(["merge", "FETCH_HEAD", "--ff-only"])).map(drop)
    }

    /// The files that have changed in one of the repository's worktrees, new ones that git doesn't ignore too, after what git says of its
    /// branch (`git status --branch`). In one that is not trusted git runs nothing of its own.
    pub(crate) fn worktree_status(&self, worktree: &Worktree, is_trusted: bool) -> Result<(String, Vec<StatusRecord>), Error> {
        let mut status = git_in(&worktree.path);
        if !is_trusted {
            status.args(self.without_programs());
        }
        status.args(["status", "--porcelain", "-z", "--branch", "--ahead-behind", "--untracked-files=all", "--ignore-submodules=dirty"]);
        let output = self.run(&mut status)?;
        let output = String::from_utf8_lossy(&output.stdout);
        let (head, records) = output.split_once('\0').unwrap_or((&output, ""));
        Ok((head.to_owned(), self.without_worktrees(crate::parse_status(records)?, &worktree.path, |record| &record.path)))
    }

    /// What is gone with one of the repository's worktrees and its branch. In one that is not trusted git runs nothing of its own.
    pub fn only_in_worktree(&self, worktree: &Worktree, is_trusted: bool) -> OnlyThere {
        let files = self.worktree_status(worktree, is_trusted).map_or(0, |(_, records)| records.len());
        let tip = match (&worktree.branch, &worktree.detached_at) {
            (Some(branch), _) => format!("refs/heads/{branch}"),
            (None, Some(hash)) => hash.clone(),
            (None, None) => return OnlyThere { files, commits: 0 },
        };
        let mut count = self.git();
        count.args(["rev-list", "--count", &tip, "--not"]);
        count.args(worktree.branch.iter().map(|branch| format!("--exclude={branch}")));
        let counted = self.run(count.args(["--branches", "--tags", "--remotes"]));
        let commits = counted.ok().and_then(|output| String::from_utf8_lossy(&output.stdout).trim().parse().ok());
        OnlyThere { files, commits: commits.unwrap_or(0) }
    }

    /// Settings for git that keep it from running what a branch has: the hooks and the monitor of the repository's settings can be files
    /// in the folder that is checked out (`core.hooksPath=.husky`), and so can filters. Those of Git LFS stay, as its files would be
    /// missing.
    fn without_programs(&self) -> Vec<String> {
        let mut settings = vec!["core.hooksPath=/dev/null".to_owned(), "core.fsmonitor=false".to_owned()];
        let listed = self.run(self.git().args(["config", "--null", "--get-regexp", r"^filter\..*\.(clean|smudge|process)$"]));
        let listed = listed.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
        for (key, program) in listed.split('\0').filter_map(|line| line.split_once('\n')) {
            if !["git-lfs ", "git lfs "].iter().any(|lfs| program.starts_with(lfs)) {
                let filter = key.rsplit_once('.').map_or(key, |(filter, _)| filter);
                settings.extend([format!("{key}="), format!("{filter}.required=false")]);
            }
        }
        settings.into_iter().flat_map(|setting| ["-c".to_owned(), setting]).collect()
    }

    /// The branch that the remote repository `origin` has checked out, as when it was cloned: usually the one that others start from.
    pub fn default_branch(&self) -> Option<String> {
        let head = line_of(&self.common_dir().join("refs/remotes/origin/HEAD"))?;
        Some(head.strip_prefix("ref: refs/remotes/origin/")?.to_owned())
    }

    /// Whether it has a commit that a worktree can start from, without running git. True if that can't be told from its files.
    pub fn has_commits(&self) -> bool {
        let shared = self.common_dir();
        // With `reftable` the branches aren't files.
        if self.current_branch().is_none() || shared.join("reftable").exists() {
            return true;
        }
        let has_branch = |folder: PathBuf| std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some());
        has_branch(shared.join("refs/heads")) || shared.join("packed-refs").exists()
    }

    /// [`Self::common_dir`] as [`LinkedWorktree::shared`] has it.
    pub fn shared_dir(&self) -> PathBuf {
        real(&self.common_dir())
    }

    /// What names the repository, whichever of its worktrees this is: its own folder, or that of a bare repository
    /// (`GitWorkingTreeDialog.resolveProjectNameBase`).
    pub fn name_folder(&self) -> PathBuf {
        let shared = self.common_dir();
        if self.git_dir == shared {
            return self.root.clone();
        }
        // A submodule's is `<repository>/.git/modules/<submodule>`.
        let is_modules = |folder: &&Path| folder.ends_with("modules") && folder.parent().is_some_and(|above| above.ends_with(".git"));
        let is_submodule = shared.ancestors().skip(1).any(|folder| is_modules(&folder));
        if is_submodule { shared } else { shared.parent().map(Path::to_owned).unwrap_or(shared) }
    }

    /// The first line of the message of what was committed here last, by git's record of what was checked out.
    pub fn last_committed(&self) -> Option<String> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        // Long enough for what else was done since.
        const END: u64 = 1 << 14;
        let mut log = std::fs::File::open(self.git_dir.join("logs/HEAD")).ok()?;
        let length = log.metadata().ok()?.len();
        log.seek(SeekFrom::Start(length.saturating_sub(END))).ok()?;
        let mut text = Vec::new();
        log.take(END).read_to_end(&mut text).ok()?;
        committed_in(&String::from_utf8_lossy(&text))
    }
}

/// The branch that git says another worktree has, and that one's folder (`GitBranchAlreadyCheckedOutInOtherWorktreeDetector`).
pub(crate) fn in_use(message: &str) -> Option<(String, PathBuf)> {
    message.lines().find_map(|line| {
        let (branch, rest) = line.split_once("fatal: '")?.1.split_once("' is already ")?;
        // Git before 2.43 has the second.
        let folder = ["used by worktree at '", "checked out at '"].iter().find_map(|text| rest.strip_prefix(text))?;
        Some((branch.to_owned(), folder.rsplit_once('\'')?.0.into()))
    })
}

/// The message of the last commit in a reflog: `commit: Message`, or with how it came about, as in `commit (amend): Message`.
fn committed_in(log: &str) -> Option<String> {
    let message = |line: &str| {
        let (kind, message) = line.split_once('\t')?.1.split_once(": ")?;
        (kind == "commit" || kind.starts_with("commit (")).then(|| message.trim().to_owned())
    };
    log.lines().rev().find_map(message).filter(|message| !message.is_empty())
}

fn worktree(path: PathBuf, git_dir: PathBuf, is_main: bool) -> Worktree {
    let repository = Repository { root: path, git_dir };
    let branch = repository.current_branch().or_else(|| repository.rebased_branch());
    let detached_at = if branch.is_none() { repository.detached_hash() } else { None };
    Worktree { path: repository.root, branch, detached_at, is_main, is_locked: false, is_prunable: false }
}

/// The folder of the worktree whose files git keeps in `git_dir`.
fn checked_out_at(git_dir: &Path) -> Option<PathBuf> {
    // It names the `.git` file there, from `git_dir` with `worktree.useRelativePaths`.
    let file = normal(&git_dir.join(line_of(&git_dir.join("gitdir"))?));
    file.parent().map(Path::to_owned)
}

/// The own folder of the repository whose files are in `common`.
fn main_folder(common: &Path) -> Option<PathBuf> {
    // `extensions.worktreeConfig` has both settings in the second file.
    let read = |name| std::fs::read_to_string(common.join(name)).unwrap_or_default();
    let setting = |key| ["config.worktree", "config"].into_iter().find_map(|file| core_setting(&read(file), key));
    if setting("bare").is_some_and(|bare| bare.eq_ignore_ascii_case("true")) {
        return None;
    }
    // A submodule's.
    if let Some(folder) = setting("worktree") {
        return Some(normal(&common.join(folder)));
    }
    common.file_name().is_some_and(|name| name == ".git").then(|| common.parent().map(Path::to_owned))?
}

/// The value of `key` in the section `[core]` of git's settings.
fn core_setting(text: &str, key: &str) -> Option<String> {
    let mut is_core = false;
    let mut value = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            is_core = line.to_ascii_lowercase().starts_with("[core]");
        } else if let Some((name, set)) = line.split_once('=')
            && is_core
            && name.trim().eq_ignore_ascii_case(key)
        {
            value = Some(set.trim().trim_matches('"').to_owned());
        }
    }
    value
}

fn line_of(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    Some(text.trim_end_matches(['\n', '\r']).to_owned()).filter(|line| !line.is_empty())
}

/// The path as the system has it, if there is something.
fn real(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Without `.` and `..`, and with the separators of the system.
fn normal(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut path, part| {
        match part {
            Component::CurDir => {}
            Component::ParentDir => _ = path.pop(),
            part => path.push(part),
        }
        path
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder {
        path: PathBuf,
        _folder: tempfile::TempDir,
    }

    fn git(folder: &Path, args: &[&str]) {
        let output = crate::git_in(folder)
            .args(["-c", "user.name=A", "-c", "user.email=a@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    /// A repository `app` with a commit on `main`.
    fn repository() -> Folder {
        let folder = tempfile::tempdir().expect("a folder");
        let path = real(folder.path());
        let app = path.join("app");
        std::fs::create_dir(&app).expect("a folder");
        git(&app, &["init", "-q", "-b", "main"]);
        git(&app, &["commit", "-q", "--allow-empty", "-m", "One"]);
        Folder { path, _folder: folder }
    }

    /// Each worktree with its folder, from the folder of all, its branch and what is special about it.
    fn told(repository: &Repository, folder: &Folder) -> Vec<String> {
        let line = |worktree: Worktree| {
            let path = crate::with_slashes(worktree.path.strip_prefix(&folder.path).expect("it is in there"));
            let head = worktree.branch.unwrap_or_else(|| if worktree.detached_at.is_some() { "a commit".into() } else { "nothing".into() });
            let marks = [(worktree.is_main, "main folder"), (worktree.is_locked, "locked"), (worktree.is_prunable, "gone")];
            marks.iter().filter(|(is, _)| *is).fold(format!("{path}: {head}"), |line, (_, mark)| format!("{line}, {mark}"))
        };
        repository.worktrees().into_iter().map(line).collect()
    }

    #[test]
    fn worktrees_are_read_as_git_lists_them() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&app, &["worktree", "add", "-q", "../side", "-b", "fix/side"]);
        git(&app, &["worktree", "add", "-q", "--detach", ".claude/worktrees/agent"]);
        git(&app, &["worktree", "add", "-q", "../gone", "-b", "gone"]);
        git(&app, &["worktree", "add", "-q", "../away", "-b", "away"]);
        git(&app, &["worktree", "lock", "../away"]);
        for gone in ["gone", "away"] {
            std::fs::remove_dir_all(folder.path.join(gone)).expect("it goes");
        }
        let expected =
            ["app: main, main folder", "app/.claude/worktrees/agent: a commit", "away: away, locked", "gone: gone, gone", "side: fix/side"];
        // The same from each of them.
        for from in ["app", "side", "app/.claude/worktrees/agent"] {
            let repository = Repository::locate(&folder.path.join(from)).expect("a repository");
            assert_eq!(told(&repository, &folder), expected, "from {from}");
            assert_eq!(real(&repository.common_dir()), app.join(".git"));
            // Git has the same ones in the same order.
            let listed = crate::git_in(repository.root()).args(["worktree", "list", "--porcelain"]).output().expect("git runs");
            let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
            let listed: Vec<_> =
                listed.lines().filter_map(|line| line.strip_prefix("worktree ")).map(|path| real(&normal(Path::new(path)))).collect();
            assert_eq!(repository.worktrees().into_iter().map(|worktree| worktree.path).collect::<Vec<_>>(), listed);
        }
    }

    #[test]
    fn a_bare_repository_has_no_main_folder() {
        let folder = repository();
        git(&folder.path, &["clone", "-q", "--bare", "app", "shared/.git"]);
        git(&folder.path.join("shared/.git"), &["worktree", "add", "-q", "../side", "-b", "side"]);
        let side = folder.path.join("shared/side");
        assert_eq!(told(&Repository::locate(&side).expect("a repository"), &folder), ["shared/side: side"]);
        let side = LinkedWorktree::at(&side).expect("a worktree");
        assert_eq!((side.main_folder(), side.shared), (None, Some(folder.path.join("shared/.git"))));
    }

    #[test]
    fn a_linked_worktree_is_told_from_other_folders() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&app, &["worktree", "add", "-q", "../side", "-b", "side"]);
        git(&app, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", "../app", "part"]);
        assert_eq!(LinkedWorktree::at(&folder.path.join("side")), Some(LinkedWorktree { shared: Some(app.join(".git")) }));
        assert_eq!(LinkedWorktree::main_of(&folder.path.join("side")), Some(app));
        for other in ["app", "app/part", "side/src", ""] {
            assert_eq!(LinkedWorktree::at(&folder.path.join(other)), None, "{other}");
        }
        // One that names the repository, which doesn't know it.
        let claims = folder.path.join("claims");
        std::fs::create_dir(&claims).expect("a folder");
        std::fs::copy(folder.path.join("side/.git"), claims.join(".git")).expect("it is copied");
        assert_eq!(LinkedWorktree::at(&claims), Some(LinkedWorktree { shared: None }));
        // One whose repository is gone.
        std::fs::write(claims.join(".git"), "gitdir: ../nowhere/.git/worktrees/claims\n").expect("it is written");
        assert_eq!(LinkedWorktree::at(&claims), Some(LinkedWorktree { shared: None }));
    }

    #[test]
    fn relative_paths_are_followed() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&app, &["worktree", "add", "-q", "../side", "-b", "side"]);
        // As with `worktree.useRelativePaths`, which older versions of git don't have.
        std::fs::write(folder.path.join("side/.git"), "gitdir: ../app/.git/worktrees/side\n").expect("it is written");
        std::fs::write(app.join(".git/worktrees/side/gitdir"), "../../../../side/.git\n").expect("it is written");
        assert_eq!(told(&Repository::locate(&app).expect("a repository"), &folder), ["app: main, main folder", "side: side"]);
        assert_eq!(LinkedWorktree::at(&folder.path.join("side")), Some(LinkedWorktree { shared: Some(app.join(".git")) }));
    }

    #[test]
    fn a_worktree_has_the_remotes_and_stashes_of_its_repository() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&app, &["worktree", "add", "-q", "../side", "-b", "side"]);
        let side = Repository::locate(&folder.path.join("side")).expect("a repository");
        assert!(!side.has_remotes() && !side.has_stashes());
        git(&app, &["remote", "add", "origin", "https://example.com/app.git"]);
        std::fs::write(app.join("new"), "text").expect("it is written");
        git(&app, &["stash", "push", "-q", "--include-untracked"]);
        assert!(side.has_remotes() && side.has_stashes());
        assert_eq!(side.written_remote().as_deref(), Some("https://example.com/app.git"));
    }

    #[test]
    fn the_last_commit_is_read_from_the_log() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&app, &["worktree", "add", "-q", "../side", "-b", "side"]);
        let side = Repository::locate(&folder.path.join("side")).expect("a repository");
        assert_eq!(side.last_committed(), None);
        for args in [&["-m", "Two: more"][..], &["--amend", "-m", "Two: \u{e4}ndern\n\nWhy"]] {
            git(side.root(), &[&["commit", "-q", "--allow-empty"], args].concat());
        }
        git(side.root(), &["reset", "-q", "--soft", "HEAD"]);
        assert_eq!(side.last_committed().as_deref(), Some("Two: \u{e4}ndern"));
        // The start of what was read may be in the middle of a line.
        assert_eq!(committed_in("mit: cut\na b C <c@d> 1 +0000\tcheckout: moving from a to b\n"), None);
    }

    #[test]
    fn makes_worktrees() {
        let folder = repository();
        let app = Repository::locate(&folder.path.join("app")).expect("a repository");
        git(&folder.path, &["init", "-q", "-b", "main", "empty"]);
        let has_commits = |name: &str| Repository::locate(&folder.path.join(name)).expect("a repository").has_commits();
        assert_eq!((has_commits("app"), has_commits("empty")), (true, false));
        let new = |name: &str, from: &str, branch: Option<&str>| NewWorktree {
            folder: folder.path.join(name),
            from: from.to_owned(),
            branch: branch.map(str::to_owned),
            is_trusted: true,
        };
        let add = |new: &NewWorktree, force| app.add_worktree(new, force, &Progress::default()).expect("not cancelled");
        assert_eq!(add(&new("side", "main", Some("fix/side")), false), Ok(()));
        let made = app.worktrees().pop().expect("a worktree");
        assert_eq!((&made.path, made.branch.as_deref()), (&folder.path.join("side"), Some("fix/side")));
        let made = Repository::locate(&made.path).expect("a repository");
        assert_eq!((app.name_folder(), made.name_folder()), (folder.path.join("app"), folder.path.join("app")));
        assert_eq!(LinkedWorktree::at(made.root()).and_then(|worktree| worktree.shared), Some(app.shared_dir()));
        // Another folder has it.
        let again = new("again", "fix/side", None);
        let Err(WorktreeFailure::InUse { branch, folder: used, .. }) = add(&again, false) else { panic!("it is in use") };
        assert_eq!((branch.as_str(), used), ("fix/side", folder.path.join("side")));
        assert_eq!(add(&again, true), Ok(()));
        assert!(matches!(add(&new("side", "main", None), false), Err(WorktreeFailure::Other(_))));
        let stopped = Progress::default();
        stopped.cancel();
        assert_eq!(app.add_worktree(&new("more", "main", Some("more")), false, &stopped), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_branch_that_is_not_trusted_runs_nothing() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = repository();
        let app = folder.path.join("app");
        let write = |name: &str, text: &str| {
            let path = app.join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
            std::fs::write(&path, text).expect("it is written");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("it can run");
        };
        let ran = folder.path.join("ran");
        let script = |name: &str| format!("#!/bin/sh\necho {name} >> '{}'\ncat\n", ran.display());
        write(".husky/post-checkout", &script("hook"));
        write("tools/filter", &script("filter"));
        write(".gitattributes", "*.txt filter=own\n");
        write("a.txt", "text\n");
        git(&app, &["add", "."]);
        git(&app, &["commit", "-q", "-m", "Programs"]);
        // As one sets a repository up that has its hooks and filters in it.
        git(&app, &["config", "core.hooksPath", ".husky"]);
        git(&app, &["config", "filter.own.smudge", &app.join("tools/filter").display().to_string()]);
        git(&app, &["config", "filter.own.required", "true"]);
        let repository = Repository::locate(&app).expect("a repository");
        let add = |name: &str, is_trusted| {
            let new = NewWorktree { folder: folder.path.join(name), from: "main".into(), branch: Some(name.into()), is_trusted };
            assert_eq!(repository.add_worktree(&new, false, &Progress::default()), Some(Ok(())));
            assert_eq!(std::fs::read_to_string(new.folder.join("a.txt")).expect("the file"), "text\n");
            std::fs::read_to_string(&ran).unwrap_or_default()
        };
        assert_eq!(add("review", false), "");
        assert_eq!(add("own", true), "filter\nhook\n");
    }

    #[test]
    fn a_worktree_inside_is_no_file_of_its_repository() {
        let folder = repository();
        let app = folder.path.join("app");
        for name in ["agents/one", "agents/two"] {
            git(&app, &["worktree", "add", "-q", "--detach", name]);
        }
        git(&app, &["init", "-q", "other"]);
        std::fs::write(app.join("other/file.txt"), "text").expect("it is written");
        std::fs::write(app.join("new.txt"), "text").expect("it is written");
        let repository = Repository::locate(&app).expect("a repository");
        let mut inside = repository.worktrees_inside(&app);
        inside.sort();
        assert_eq!(inside, [app.join("agents/one"), app.join("agents/two")]);
        assert_eq!(repository.worktrees_inside(&app.join("agents/two")), Vec::<PathBuf>::new());
        // Another repository is told of as before.
        let status = repository.status(false).expect("the status");
        assert_eq!(status.unversioned, [PathBuf::from("new.txt"), "other/".into()]);
        assert_eq!(repository.status_of(Path::new("agents")), Ok(Vec::new()));
        assert_eq!(repository.untracked_files(&["agents".into(), "new.txt".into()]), Ok([PathBuf::from("new.txt")].into()));
        let main = &repository.worktrees()[0];
        assert_eq!(repository.only_in_worktree(main, true).files, 2);
    }

    #[test]
    fn a_branch_is_updated_where_it_is() {
        let folder = repository();
        let (app, side) = (folder.path.join("app"), folder.path.join("side"));
        git(&app, &["worktree", "add", "-q", "-b", "side", &side.display().to_string()]);
        git(&folder.path, &["clone", "-q", "app", "far"]);
        git(&app, &["remote", "add", "origin", &folder.path.join("far").display().to_string()]);
        let far = folder.path.join("far");
        for (key, value) in [("user.name", "A"), ("user.email", "a@example.org"), ("commit.gpgsign", "false")] {
            git(&far, &["config", key, value]);
        }
        let repository = Repository::locate(&app).expect("a repository");
        let far_commit = || {
            git(&far, &["commit", "-q", "--allow-empty", "-m", "More"]);
            Repository::locate(&far).and_then(|far| far.head())
        };
        let head = || Repository::locate(&side).and_then(|side| side.head());
        for is_trusted in [true, false] {
            let there = far_commit();
            assert_eq!(repository.update_worktree(&side, "origin", "main", is_trusted), Ok(()));
            assert_eq!(head(), there);
        }
        // Not when it has commits of its own.
        git(&side, &["commit", "-q", "--allow-empty", "-m", "Mine"]);
        far_commit();
        assert!(repository.update_worktree(&side, "origin", "main", true).is_err());
    }

    #[test]
    fn what_goes_with_a_worktree() {
        let folder = repository();
        let app = folder.path.join("app");
        std::fs::write(app.join(".gitignore"), "out\n").expect("it is written");
        git(&app, &["add", "."]);
        git(&app, &["commit", "-q", "-m", "Ignore"]);
        for (name, of) in [("side", vec!["-b", "side"]), ("loose", vec!["--detach"])] {
            let path = folder.path.join(name);
            git(&app, &[&["worktree", "add", "-q"], &of[..], &[&path.display().to_string()]].concat());
            git(&path, &["commit", "-q", "--allow-empty", "-m", name]);
        }
        let side = folder.path.join("side");
        for name in ["new/a.txt", "new/b.txt", "out", ".gitignore"] {
            std::fs::create_dir_all(side.join("new")).expect("a folder");
            std::fs::write(side.join(name), "out\nmore\n").expect("it is written");
        }
        let repository = Repository::locate(&app).expect("a repository");
        let only = |name: &str| {
            let worktrees = repository.worktrees();
            let worktree = worktrees.iter().find(|worktree| worktree.path.ends_with(name)).expect("it is there");
            let [trusted, other] = [true, false].map(|is_trusted| repository.only_in_worktree(worktree, is_trusted));
            assert_eq!(trusted, other);
            (trusted.files, trusted.commits)
        };
        assert_eq!((only("side"), only("loose")), ((3, 1), (0, 1)));
        // A commit that another branch, a remote one or a tag has isn't lost.
        git(&app, &["update-ref", "refs/remotes/origin/side", "side"]);
        git(&app, &["tag", "--no-sign", "kept", &repository.worktrees()[1].detached_at.clone().expect("a commit")]);
        assert_eq!((only("side"), only("loose")), ((3, 0), (0, 0)));

        // Checked out here too, if the user wants to.
        let target = crate::Checkout::Reference("side".into());
        let Err(crate::UpdateFailure::InUse { branch, folder: used, .. }) = repository.checkout(&target, false) else { panic!("in use") };
        assert_eq!((branch.as_str(), &used), ("side", &side));
        assert_eq!(repository.checkout_shared(&target, false), Ok(()));
        git(&app, &["checkout", "-q", "main"]);

        assert_eq!(repository.remove_worktree(&side), Ok(()));
        assert!(!side.exists());
        assert_eq!(told(&repository, &folder).len(), 2);
        // The branch stays. One that is locked is told of, and one whose folder is gone goes.
        assert!(repository.refs().expect("the branches").iter().any(|r| r.name == "side"));
        let loose = folder.path.join("loose");
        git(&app, &["worktree", "lock", &loose.display().to_string()]);
        assert!(repository.remove_worktree(&loose).is_err_and(|error| error.0.contains("locked")));
        git(&app, &["worktree", "unlock", &loose.display().to_string()]);
        std::fs::remove_dir_all(&loose).expect("it is gone");
        assert_eq!(repository.remove_worktree(&loose), Ok(()));
        assert_eq!(told(&repository, &folder).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_one_leaves_nothing() {
        let folder = repository();
        let app = folder.path.join("app");
        let started = folder.path.join("started");
        std::fs::write(app.join(".gitattributes"), "*.txt filter=slow\n").expect("it is written");
        std::fs::write(app.join("a.txt"), "text\n").expect("it is written");
        git(&app, &["add", "."]);
        git(&app, &["commit", "-q", "-m", "Slow"]);
        git(&app, &["config", "filter.slow.smudge", &format!("touch '{}'; sleep 5; cat", started.display())]);
        let repository = Repository::locate(&app).expect("a repository");
        let new = NewWorktree { folder: folder.path.join("new"), from: "main".into(), branch: Some("new".into()), is_trusted: true };
        let progress = Progress::default();
        let (cancel, begun) = (progress.clone(), std::time::Instant::now());
        let canceller = std::thread::spawn(move || {
            while !started.exists() && begun.elapsed().as_secs() < 10 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            cancel.cancel();
        });
        assert_eq!(repository.add_worktree(&new, false, &progress), None);
        canceller.join().expect("it ends");
        assert!(!new.folder.exists());
        let refs = repository.refs().expect("the branches");
        assert!(refs.iter().all(|r| r.name != "new") && repository.worktrees().iter().all(|worktree| worktree.path != new.folder));
        // It can be made after all.
        git(&app, &["config", "filter.slow.smudge", "cat"]);
        assert_eq!(repository.add_worktree(&new, false, &Progress::default()), Some(Ok(())));
    }

    #[test]
    fn the_default_branch_is_that_of_the_remote() {
        let folder = repository();
        let app = folder.path.join("app");
        git(&folder.path, &["clone", "-q", "app", "copy"]);
        let of = |path: &Path| Repository::locate(path).expect("a repository").default_branch();
        assert_eq!((of(&app), of(&folder.path.join("copy"))), (None, Some("main".to_owned())));
    }

    #[test]
    fn settings_are_read_from_their_section() {
        let text = "[core]\n\trepositoryformatversion = 0\n\tBare = true\n[submodule \"x\"]\n\tworktree = no\n";
        assert_eq!(core_setting(text, "bare").as_deref(), Some("true"));
        assert_eq!(core_setting(text, "worktree"), None);
    }
}
