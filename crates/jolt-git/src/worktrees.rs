// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/shared/src/git4idea/GitWorkingTree.kt
// - plugins/git4idea/backend/src/workingTrees/GitWorktreeListParser.kt

//! The worktrees of a repository. IntelliJ asks git for them (`git worktree list`). Here they are read from the repository's files,
//! so that they can be told of a project that isn't open or isn't trusted, where no git command may run.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::Repository;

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

    /// When files were last checked out, added or committed.
    pub fn last_used(&self) -> Option<SystemTime> {
        let modified = |name| std::fs::metadata(self.git_dir.join(name)).and_then(|file| file.modified()).ok();
        ["index", "HEAD", "logs/HEAD"].into_iter().filter_map(modified).max()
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
    fn settings_are_read_from_their_section() {
        let text = "[core]\n\trepositoryformatversion = 0\n\tBare = true\n[submodule \"x\"]\n\tworktree = no\n";
        assert_eq!(core_setting(text, "bare").as_deref(), Some("true"));
        assert_eq!(core_setting(text, "worktree"), None);
    }
}
