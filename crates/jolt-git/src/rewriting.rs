//! Rewriting the current branch's last commits: with other messages, without some of them, or with some made one.
//!
//! Git's rebase does that in the working tree. [`Repository::rewrite`] makes the new commits without it where their changes fit
//! together by themselves, and touches only the files that end up different. That is quick, works with local changes around, and
//! leaves files that stay the same alone. [`Repository::rebase_by`] has git do it, which can stop at conflicts.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Commit, Error, Repository, Result, UpdateFailure, rebase_outcome};

/// What becomes of a commit (`GitRebaseEntry.Action`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    /// It gets another message.
    Reword(String),
    /// The rebase stops after it.
    Edit,
    /// Its changes go into the commit before it.
    Fixup,
    Drop,
    /// Not a commit, but a branch by its full name, which goes to what the entries before it make (`rebase.updateRefs`).
    UpdateRef,
}

impl RebaseAction {
    /// Its command in git's list.
    pub fn command(&self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword(_) => "reword",
            Self::Edit => "edit",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
            Self::UpdateRef => "update-ref",
        }
    }
}

/// A commit to go through, and what becomes of it (`GitRebaseEntry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseEntry {
    pub commit: String,
    pub action: RebaseAction,
}

/// What a branch was and is (`GitCommitEditingOperationResult.Complete`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewritten {
    pub old_head: String,
    pub new_head: String,
    /// The oldest commit that is new, if any is.
    pub first_new: Option<String>,
    /// What the commits that were rewritten are now.
    pub commits: HashMap<String, String>,
    pub branches: Vec<MovedBranch>,
}

/// Another branch that went along with its commit, by its full name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedBranch {
    pub name: String,
    pub from: String,
    pub to: String,
}

/// A commit as it is stored.
#[derive(Clone, Debug, Default)]
struct Source {
    tree: String,
    parents: Vec<String>,
    author: String,
    encoding: Option<String>,
    message: Vec<u8>,
}

impl Source {
    fn parse(content: &[u8]) -> Option<Self> {
        let end = content.windows(2).position(|pair| pair == b"\n\n")?;
        let mut source = Self { message: content[end + 2..].to_vec(), ..Self::default() };
        for line in content[..end].split(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(line);
            let Some((key, value)) = line.split_once(' ') else { continue };
            match key {
                "tree" => source.tree = value.to_owned(),
                "parent" => source.parents.push(value.to_owned()),
                "author" => source.author = value.to_owned(),
                "encoding" => source.encoding = Some(value.to_owned()),
                // Also the further lines of a signature, which start with a space.
                _ => {}
            }
        }
        Some(source)
    }

    /// The author's name, address and time.
    fn author(&self) -> Option<(&str, &str, &str)> {
        let (name, rest) = self.author.split_once('<')?;
        let (email, time) = rest.rsplit_once('>')?;
        Some((name.trim(), email, time.trim()))
    }
}

/// A commit being made, which others may still go into.
struct Pending {
    source: Source,
    /// The commit that it is as it stands.
    unchanged: Option<String>,
    /// The commits in it.
    from: Vec<String>,
}

/// Why commits can't be rewritten without the working tree.
enum Obstacle {
    /// Changes don't fit, or a stop is asked for: git has to do it.
    NeedsGit,
    Failed(Error),
}

impl From<Error> for Obstacle {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl Repository {
    /// The commits after `base`, or all without one, up to `HEAD`, the oldest first, as git's rebase goes through them.
    pub fn commits_after(&self, base: Option<&str>) -> Result<Vec<String>> {
        let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
        let output = self.run(self.git().args(["rev-list", "--reverse", "--topo-order", "--no-merges", &range, "--"]))?;
        Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect())
    }

    /// The same with what they are.
    pub fn commits_to_rebase(&self, base: Option<&str>) -> Result<Vec<Commit>> {
        let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
        self.log_with(&["--reverse", "--topo-order", "--no-merges", &range])
    }

    /// Makes the commits after `base` anew by `entries`, the oldest first, and moves the branch there. Nothing has happened if that
    /// needs git's rebase, for which it gives `None`.
    pub fn rewrite(&self, base: Option<&str>, entries: &[RebaseEntry]) -> Result<Option<Rewritten>> {
        let old_head = self.head().ok_or_else(|| Error("HEAD has no commit".to_owned()))?;
        let made = match self.make_commits(base, &self.with_branches(entries)?) {
            Ok(made) => made,
            Err(Obstacle::NeedsGit) => return Ok(None),
            Err(Obstacle::Failed(error)) => return Err(error),
        };
        let Some(new_head) = made.head else { return Ok(None) };
        match self.move_head(&old_head, &new_head, "rewrite commits") {
            Ok(()) => {}
            Err(MoveFailure::LocalChanges) => return Ok(None),
            Err(MoveFailure::Error(error)) => return Err(error),
        }
        let branches = self.branches_along()?.into_iter().filter_map(|(name, from)| {
            let (_, to) = made.branches.iter().find(|(branch, to)| *branch == name && *to != from)?;
            Some(MovedBranch { name, from, to: to.clone() })
        });
        let branches = branches.collect::<Vec<_>>();
        self.move_branches(&branches)?;
        Ok(Some(Rewritten { old_head, new_head, first_new: made.first_new, commits: made.commits, branches }))
    }

    /// Gives a commit that `HEAD` has another message. The commits after it are made anew, merges included; no file changes.
    pub fn reword(&self, commit: &str, message: &str) -> Result<Rewritten> {
        let old_head = self.head().ok_or_else(|| Error("HEAD has no commit".to_owned()))?;
        let range = format!("{commit}..HEAD");
        let output = self.run(self.git().args(["rev-list", "--reverse", "--topo-order", "--ancestry-path", &range, "--"]))?;
        let mut commits = vec![commit.to_owned()];
        commits.extend(String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned));
        let mut sources = self.sources(&commits)?;
        let mut made: HashMap<String, String> = HashMap::new();
        for hash in &commits {
            let mut source = sources.remove(hash).ok_or_else(|| Error(format!("cannot read commit {hash}")))?;
            if hash == commit {
                let message = self.clean_message(message)?;
                if message == source.message {
                    return Ok(Rewritten { new_head: old_head.clone(), old_head, first_new: None, commits: made, branches: Vec::new() });
                }
                (source.message, source.encoding) = (message, None);
            }
            for parent in &mut source.parents {
                if let Some(new) = made.get(parent) {
                    *parent = new.clone();
                }
            }
            made.insert(hash.clone(), self.write_commit(&source, true)?);
        }
        let new_head = made.get(&old_head).cloned().ok_or_else(|| Error(format!("HEAD doesn't have commit {commit}")))?;
        self.move_head(&old_head, &new_head, "reword commit").map_err(MoveFailure::into_error)?;
        let branches = self.branches_along()?.into_iter().filter_map(|(name, from)| {
            let to = made.get(&from)?.clone();
            Some(MovedBranch { name, from, to })
        });
        let branches = branches.collect::<Vec<_>>();
        self.move_branches(&branches)?;
        Ok(Rewritten { first_new: made.get(commit).cloned(), old_head, new_head, commits: made, branches })
    }

    /// Takes a rewriting back (`GitCommitEditingOperationResult.Complete.undo`). It is refused where local changes are in the way.
    pub fn undo_rewriting(&self, rewritten: &Rewritten) -> Result<()> {
        self.move_head(&rewritten.new_head, &rewritten.old_head, "undo rewriting commits").map_err(MoveFailure::into_error)?;
        let back = |branch: &MovedBranch| MovedBranch { name: branch.name.clone(), from: branch.to.clone(), to: branch.from.clone() };
        self.move_branches(&rewritten.branches.iter().map(back).collect::<Vec<_>>())
    }

    /// Has git rebase the commits after `base` by `entries` (`GitCommitEditingOperation.rebase`). It can stop at conflicts, and goes
    /// on with [`Repository::rebase_continue`], which knows the messages, too.
    pub fn rebase_by(&self, base: Option<&str>, entries: &[RebaseEntry]) -> std::result::Result<(), UpdateFailure> {
        let args = ["--interactive", "--no-autosquash", base.unwrap_or("--root")].map(str::to_owned);
        self.plan_rebase(entries).map_err(|error| UpdateFailure::Error(error.to_string()))?;
        let editor = format!("sh '{}'", shell_path(&self.plan_folder().join(LIST_EDITOR)));
        let mut command = self.rebase_command(&args);
        let result = rebase_outcome(command.env("GIT_SEQUENCE_EDITOR", editor).output());
        self.forget_finished_plan();
        result
    }

    /// `git rebase` with what answers for the commits' messages: the plan's, and what git proposes for the others.
    pub(crate) fn rebase_command(&self, args: &[String]) -> Command {
        let editor = self.plan_folder().join(MESSAGE_EDITOR);
        let editor = if editor.is_file() { format!("sh '{}'", shell_path(&editor)) } else { "true".to_owned() };
        let mut command = self.git();
        // Lines that start with "#" are a part of a message.
        command.args(["-c", "core.commentChar=\u{1}", "-c", "rebase.rebaseMerges=false", "rebase"]).args(args).env("GIT_EDITOR", editor);
        command
    }

    fn plan_folder(&self) -> PathBuf {
        self.git_dir().join("jolt-rebase")
    }

    /// Writes what the rebase does, and the programs that git asks for it: its list of commits, and the messages of those that get
    /// another one by their hashes. They stay there while the rebase waits at conflicts, for as long as it is the same one.
    fn plan_rebase(&self, entries: &[RebaseEntry]) -> Result<()> {
        let folder = self.plan_folder();
        let write = |name: &str, content: &[u8]| {
            let path = folder.join(name);
            std::fs::write(&path, content).map_err(|error| Error(format!("cannot write {}: {error}", path.display())))
        };
        std::fs::remove_dir_all(&folder).ok();
        std::fs::create_dir_all(&folder).map_err(|error| Error(format!("cannot make {}: {error}", folder.display())))?;
        let mut list = String::new();
        for entry in self.with_branches(entries)? {
            list.push_str(&format!("{} {}\n", entry.action.command(), entry.commit));
            if let RebaseAction::Reword(message) = &entry.action {
                write(&entry.commit, message.as_bytes())?;
            }
        }
        write("list", list.as_bytes())?;
        write("head", self.head().unwrap_or_default().as_bytes())?;
        write(LIST_EDITOR, b"cp \"$(dirname \"$0\")/list\" \"$1\"\n")?;
        write(MESSAGE_EDITOR, MESSAGE_EDITOR_TEXT.as_bytes())
    }

    /// The entries with those for the branches that go along, unless they have some already: after the commit that a branch is on, and
    /// after what goes into that.
    fn with_branches(&self, entries: &[RebaseEntry]) -> Result<Vec<RebaseEntry>> {
        if entries.iter().any(|entry| entry.action == RebaseAction::UpdateRef) {
            return Ok(entries.to_vec());
        }
        let branches = self.branches_along()?;
        let mut all = Vec::with_capacity(entries.len());
        let mut here = Vec::new();
        for entry in entries {
            if entry.action != RebaseAction::Fixup {
                all.append(&mut here);
            }
            all.push(entry.clone());
            let on_it = branches.iter().filter(|(_, commit)| *commit == entry.commit);
            here.extend(on_it.map(|(branch, _)| RebaseEntry { commit: branch.clone(), action: RebaseAction::UpdateRef }));
        }
        all.append(&mut here);
        Ok(all)
    }

    /// Forgets the plan once its rebase has ended.
    pub(crate) fn forget_finished_plan(&self) {
        let folder = self.plan_folder();
        if folder.is_dir() && !self.git_dir().join("rebase-merge").is_dir() {
            std::fs::remove_dir_all(folder).ok();
        }
    }

    fn make_commits(&self, base: Option<&str>, entries: &[RebaseEntry]) -> std::result::Result<Made, Obstacle> {
        let is_commit = |entry: &&RebaseEntry| entry.action != RebaseAction::UpdateRef;
        let hashes: Vec<String> = entries.iter().filter(is_commit).map(|entry| entry.commit.clone()).collect();
        let mut wanted = hashes.clone();
        wanted.extend(base.map(str::to_owned));
        let mut sources = self.sources(&wanted)?;
        let parents: HashSet<String> = sources.values().flat_map(|source| source.parents.clone()).collect();
        let missing: Vec<String> = parents.into_iter().filter(|parent| !sources.contains_key(parent)).collect();
        sources.extend(self.sources(&missing)?);
        let mut maker = Maker { repository: self, sources, made: Made::default(), pending: None };
        maker.made.head = base.map(str::to_owned);
        for entry in entries {
            maker.take(entry)?;
        }
        maker.finish()
    }

    /// The commits with these hashes as they are stored.
    fn sources(&self, hashes: &[String]) -> Result<HashMap<String, Source>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let content = self.fed(self.git().args(["cat-file", "--batch"]), (hashes.join("\n") + "\n").as_bytes())?;
        let mut sources = HashMap::new();
        let mut rest = content.as_slice();
        // "<hash> commit <size>", its content and a line break.
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            let head = String::from_utf8_lossy(&rest[..end]).into_owned();
            let mut words = head.split(' ');
            let (hash, kind, size) = (words.next(), words.next(), words.next().and_then(|size| size.parse::<usize>().ok()));
            let (Some(hash), Some("commit"), Some(size)) = (hash, kind, size) else {
                if head.is_empty() {
                    break;
                }
                return Err(Error(format!("cannot read commit {head}")));
            };
            let content = rest.get(end + 1..end + 1 + size).ok_or_else(|| Error(format!("cannot read commit {hash}")))?;
            sources.insert(hash.to_owned(), Source::parse(content).ok_or_else(|| Error(format!("cannot read commit {hash}")))?);
            rest = rest.get(end + size + 2..).unwrap_or_default();
        }
        Ok(sources)
    }

    /// A message as `git commit` stores it: without blank lines and blanks at the ends.
    fn clean_message(&self, message: &str) -> Result<Vec<u8>> {
        self.fed(self.git().arg("stripspace"), message.as_bytes())
    }

    /// Stores a commit with its author, by the user and at this time. The final one is signed if the user's commits are.
    fn write_commit(&self, source: &Source, is_final: bool) -> Result<String> {
        let unreadable = || Error(format!("cannot read the author \"{}\"", source.author));
        let (name, email, time) = source.author().ok_or_else(unreadable)?;
        let mut command = self.git();
        // The message stays as it is stored, whatever that is in.
        let encoding = source.encoding.as_deref().unwrap_or("UTF-8");
        command.args(["-c", &format!("i18n.commitEncoding={encoding}"), "commit-tree"]);
        if is_final && self.signs_commits() {
            command.arg("-S");
        }
        for parent in &source.parents {
            command.args(["-p", parent]);
        }
        command.args(["-F", "-", &source.tree]);
        command.env("GIT_AUTHOR_NAME", name).env("GIT_AUTHOR_EMAIL", email).env("GIT_AUTHOR_DATE", format!("@{time}"));
        let output = self.fed(&mut command, &source.message)?;
        Ok(String::from_utf8_lossy(&output).trim().to_owned())
    }

    fn signs_commits(&self) -> bool {
        self.is_set("commit.gpgsign")
    }

    fn is_set(&self, option: &str) -> bool {
        let output = self.run(self.git().args(["config", "--type=bool", "--get", option]));
        output.is_ok_and(|output| output.stdout.starts_with(b"true"))
    }

    /// Runs git with `input`, and gives what it writes.
    fn fed(&self, command: &mut Command, input: &[u8]) -> Result<Vec<u8>> {
        let spawned = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = spawned.map_err(|error| Error(format!("cannot run git: {error}")))?;
        // It may write before it has read everything.
        let writer = child.stdin.take().map(|mut stdin| {
            let input = input.to_vec();
            std::thread::spawn(move || stdin.write_all(&input))
        });
        let output = child.wait_with_output().map_err(|error| Error(format!("cannot run git: {error}")))?;
        if !output.status.success() {
            return Err(Error(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
        }
        if let Some(Ok(Err(error))) = writer.map(|writer| writer.join()) {
            return Err(Error(error.to_string()));
        }
        Ok(output.stdout)
    }

    /// Moves the branch from the commit `old` to `new`, with the files that differ between them. What is staged and changed elsewhere
    /// stays.
    fn move_head(&self, old: &str, new: &str, reason: &str) -> std::result::Result<(), MoveFailure> {
        if old == new {
            return Ok(());
        }
        let tree = |commit: &str| self.run(self.git().args(["rev-parse", &format!("{commit}^{{tree}}")])).map(|output| output.stdout);
        let files_differ = tree(old).map_err(MoveFailure::Error)? != tree(new).map_err(MoveFailure::Error)?;
        let read = |from: &str, to: &str| self.run(self.git().args(["read-tree", "-m", "-u", from, to]));
        if files_differ {
            // Without it files that were only touched look changed.
            self.run(self.git().args(["update-index", "-q", "--refresh"])).ok();
            read(old, new).map_err(|_| MoveFailure::LocalChanges)?;
        }
        if let Err(error) = self.run(self.git().args(["update-ref", "-m", reason, "HEAD", new, old])) {
            // Somebody else moved it.
            if files_differ {
                read(new, old).ok();
            }
            return Err(MoveFailure::Error(error));
        }
        self.run(self.git().args(["update-ref", "ORIG_HEAD", old])).ok();
        Ok(())
    }

    /// Whether the commits whose messages say so go into the ones they are for when git makes a rebase's list.
    pub fn arranges_fixups(&self) -> bool {
        self.is_set("rebase.autoSquash")
    }

    /// The local branches that go along when their commits are rebased (`rebase.updateRefs`), by their full names, with those: not
    /// one that a working tree is on.
    pub fn branches_along(&self) -> Result<Vec<(String, String)>> {
        if !self.is_set("rebase.updateRefs") {
            return Ok(Vec::new());
        }
        let format = "--format=%(worktreepath)%09%(refname)%09%(objectname)";
        let output = self.run(self.git().args(["for-each-ref", format, "refs/heads"]))?;
        let branch = |line: &str| {
            let (name, commit) = line.strip_prefix('\t')?.split_once('\t')?;
            Some((name.to_owned(), commit.to_owned()))
        };
        Ok(String::from_utf8_lossy(&output.stdout).lines().filter_map(branch).collect())
    }

    fn move_branches(&self, branches: &[MovedBranch]) -> Result<()> {
        for MovedBranch { name, from, to } in branches {
            self.run(self.git().args(["update-ref", "-m", "rewrite commits", name, to, from]))?;
        }
        Ok(())
    }
}

const LIST_EDITOR: &str = "list-editor";
const MESSAGE_EDITOR: &str = "message-editor";
/// Gives the commit that git is at (the last line of "done") the message that the plan has for it. Another rebase than the plan's
/// has another "orig-head".
const MESSAGE_EDITOR_TEXT: &str = r#"plan=$(dirname "$0")
state=$plan/../rebase-merge
[ "$(cat "$state/orig-head")" = "$(cat "$plan/head")" ] || exit 0
commit=$(tail -n 1 "$state/done" | cut -d ' ' -f 2)
[ -n "$commit" ] || exit 0
for message in "$plan/$commit"*; do
  if [ -f "$message" ]; then cp "$message" "$1"; fi
done
"#;

/// A path in single quotes for git's shell, which wants slashes on Windows, too.
fn shell_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path.into_owned() };
    path.replace('\'', r"'\''")
}

/// Why the branch can't be moved.
enum MoveFailure {
    /// Files that have to change have local changes.
    LocalChanges,
    Error(Error),
}

impl MoveFailure {
    fn into_error(self) -> Error {
        match self {
            Self::LocalChanges => Error("Local changes would be overwritten".to_owned()),
            Self::Error(error) => error,
        }
    }
}

/// The commits that have been made.
#[derive(Default)]
struct Made {
    head: Option<String>,
    first_new: Option<String>,
    commits: HashMap<String, String>,
    /// Where the branches that go along are to be, by their full names.
    branches: Vec<(String, String)>,
}

struct Maker<'a> {
    repository: &'a Repository,
    sources: HashMap<String, Source>,
    made: Made,
    pending: Option<Pending>,
}

impl Maker<'_> {
    fn take(&mut self, entry: &RebaseEntry) -> std::result::Result<(), Obstacle> {
        if entry.action == RebaseAction::UpdateRef {
            self.finish_pending()?;
            let head = self.made.head.clone().ok_or(Obstacle::NeedsGit)?;
            self.made.branches.push((entry.commit.clone(), head));
            return Ok(());
        }
        let mut source = self.source(&entry.commit)?;
        if source.parents.len() > 1 {
            return Err(Obstacle::NeedsGit);
        }
        match &entry.action {
            RebaseAction::Edit => return Err(Obstacle::NeedsGit),
            RebaseAction::Drop => return Ok(()),
            RebaseAction::Fixup => {
                let mut pending = self.pending.take().ok_or(Obstacle::NeedsGit)?;
                if self.tree_before(&source)? == Some(&pending.source.tree) {
                    pending.source.tree = source.tree;
                } else {
                    let onto = match &pending.unchanged {
                        Some(commit) => commit.clone(),
                        None => self.repository.write_commit(&pending.source, false)?,
                    };
                    pending.source.tree = self.merged(&onto, &entry.commit, &source)?;
                }
                pending.unchanged = None;
                pending.from.push(entry.commit.clone());
                self.pending = Some(pending);
                return Ok(());
            }
            RebaseAction::Pick | RebaseAction::Reword(_) | RebaseAction::UpdateRef => {}
        }
        self.finish_pending()?;
        let mut unchanged = source.parents.first() == self.made.head.as_ref();
        if !unchanged {
            let onto = self.made.head.clone().ok_or(Obstacle::NeedsGit)?;
            let tree = self.source(&onto)?.tree;
            let before = self.tree_before(&source)?.cloned();
            if before.as_ref() != Some(&tree) {
                let is_empty = before.as_ref() == Some(&source.tree);
                source.tree = self.merged(&onto, &entry.commit, &source)?;
                // Nothing of it is left: git asks what to do about it.
                if source.tree == tree && !is_empty {
                    return Err(Obstacle::NeedsGit);
                }
            }
            source.parents = vec![onto];
        }
        if let RebaseAction::Reword(message) = &entry.action {
            let message = self.repository.clean_message(message)?;
            if message != source.message {
                (source.message, source.encoding, unchanged) = (message, None, false);
            }
        }
        self.pending = Some(Pending { source, unchanged: unchanged.then(|| entry.commit.clone()), from: vec![entry.commit.clone()] });
        Ok(())
    }

    fn source(&self, commit: &str) -> Result<Source> {
        self.sources.get(commit).cloned().ok_or_else(|| Error(format!("cannot read commit {commit}")))
    }

    /// The files before a commit, if it isn't the first one.
    fn tree_before(&self, source: &Source) -> Result<Option<&String>> {
        let Some(parent) = source.parents.first() else { return Ok(None) };
        let parent = self.sources.get(parent).ok_or_else(|| Error(format!("cannot read commit {parent}")))?;
        Ok(Some(&parent.tree))
    }

    /// The files that a commit's changes make of those in `onto` (a cherry-pick).
    fn merged(&self, onto: &str, commit: &str, source: &Source) -> std::result::Result<String, Obstacle> {
        // Git before 2.40 can't, and says so.
        let before = source.parents.first().ok_or(Obstacle::NeedsGit)?;
        let mut command = self.repository.git();
        command.args(["merge-tree", "--write-tree", "--no-messages", &format!("--merge-base={before}"), onto, commit]);
        let output = self.repository.run(&mut command).map_err(|_| Obstacle::NeedsGit)?;
        Ok(String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().to_owned())
    }

    fn finish_pending(&mut self) -> std::result::Result<(), Obstacle> {
        let Some(pending) = self.pending.take() else { return Ok(()) };
        let commit = match pending.unchanged {
            Some(commit) => commit,
            None => {
                // Commits that take each other back make an empty one: git asks about it.
                if pending.from.len() > 1 && self.tree_before(&pending.source)? == Some(&pending.source.tree) {
                    return Err(Obstacle::NeedsGit);
                }
                let commit = self.repository.write_commit(&pending.source, true)?;
                self.made.first_new.get_or_insert_with(|| commit.clone());
                self.sources.insert(commit.clone(), pending.source);
                commit
            }
        };
        for from in pending.from.into_iter().filter(|from| *from != commit) {
            self.made.commits.insert(from, commit.clone());
        }
        self.made.head = Some(commit);
        Ok(())
    }

    fn finish(mut self) -> std::result::Result<Made, Obstacle> {
        self.finish_pending()?;
        Ok(self.made)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::tests::{git, repository};

    /// `main` with the commits "one" to "four", each of which changes a line of its own in "lines.txt" and adds a file.
    fn four_commits() -> (tempfile::TempDir, Repository, Vec<String>) {
        let (dir, repository) = repository();
        let path = dir.path();
        let mut lines: Vec<String> = (1..=40).map(|line| format!("line {line}\n")).collect();
        std::fs::write(path.join("lines.txt"), lines.concat()).unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-q", "-m", "lines"]);
        let mut commits = Vec::new();
        for (index, name) in ["one", "two", "three", "four"].into_iter().enumerate() {
            lines[index * 10] = format!("changed by {name}\n");
            std::fs::write(path.join("lines.txt"), lines.concat()).unwrap();
            std::fs::write(path.join(format!("{name}.txt")), name).unwrap();
            git(path, &["add", "."]);
            let author = format!("Author {name} <{name}@example.org>");
            git(path, &["commit", "-q", "-m", name, "-m", "# not a comment", "--author", &author, "--date", "2020-01-02T03:04:05+0600"]);
            commits.push(git(path, &["rev-parse", "HEAD"]));
        }
        (dir, repository, commits)
    }

    fn plan(commits: &[String], actions: &[RebaseAction]) -> Vec<RebaseEntry> {
        commits.iter().zip(actions).map(|(commit, action)| RebaseEntry { commit: commit.clone(), action: action.clone() }).collect()
    }

    fn log(dir: &Path) -> String {
        git(dir, &["log", "--reverse", "--format=%s", "HEAD~3..HEAD"]).replace('\n', " ")
    }

    use RebaseAction::{Drop, Edit, Fixup, Pick, Reword};

    #[test]
    fn a_message_changes_without_the_files() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        // Local changes, staged and not, don't matter.
        std::fs::write(path.join("one.txt"), "mine").unwrap();
        std::fs::write(path.join("two.txt"), "staged").unwrap();
        git(path, &["add", "two.txt"]);
        let status = git(path, &["status", "--short"]);
        let rewritten = repository.reword(&commits[1], "\n\nanother  \n\n\n# text\n\n").unwrap();
        assert_eq!(git(path, &["status", "--short"]), status);
        assert_eq!(
            git(path, &["log", "-1", "--format=%B|%an|%ae|%ai", &rewritten.commits[&commits[1]]]).replace('\n', "/"),
            "another//# text/|Author two|two@example.org|2020-01-02 03:04:05 +0600"
        );
        assert_eq!(log(path), "another three four");
        assert_eq!((rewritten.old_head.as_str(), &rewritten.new_head), (commits[3].as_str(), &git(path, &["rev-parse", "HEAD"])));
        assert_eq!(rewritten.first_new.as_ref(), rewritten.commits.get(&commits[1]));
        assert_eq!(git(path, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(git(path, &["rev-parse", "ORIG_HEAD"]), commits[3]);
        repository.undo_rewriting(&rewritten).unwrap();
        assert_eq!((git(path, &["rev-parse", "HEAD"]), git(path, &["status", "--short"])), (commits[3].clone(), status));
        // The same message leaves everything.
        let same = repository.reword(&commits[1], "two\n\n# not a comment").unwrap();
        assert_eq!((same.new_head, same.first_new), (commits[3].clone(), None));
    }

    #[test]
    fn a_message_below_a_merge_changes() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        git(path, &["merge", "-q", "--no-edit", "other"]);
        let graph = |path: &Path| git(path, &["log", "--graph", "--format=%s"]);
        let before = graph(path);
        repository.reword(&commits[0], "first of all").unwrap();
        assert_eq!(graph(path), before.replace("one", "first of all"));
        assert_eq!(git(path, &["rev-parse", "HEAD^2"]), git(path, &["rev-parse", "other"]));
    }

    #[test]
    fn commits_are_dropped_and_made_one() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        let base = git(path, &["rev-parse", "HEAD~4"]);
        assert_eq!(repository.commits_after(Some(&base)).unwrap(), commits);
        std::fs::write(path.join("one.txt"), "mine").unwrap();
        let entries = plan(&commits, &[Pick, Drop, Pick, Pick]);
        let rewritten = repository.rewrite(Some(&base), &entries).unwrap().unwrap();
        assert_eq!((log(path).as_str(), git(path, &["status", "--short"]).as_str()), ("one three four", "M one.txt"));
        assert!(!path.join("two.txt").exists());
        let text = std::fs::read_to_string(path.join("lines.txt")).unwrap();
        assert!(text.contains("line 11\n") && text.contains("changed by three\n"));
        // What was before stays the same commit.
        assert_eq!(git(path, &["rev-parse", "HEAD~2"]), commits[0]);
        assert_eq!(rewritten.first_new, Some(git(path, &["rev-parse", "HEAD~1"])));
        repository.undo_rewriting(&rewritten).unwrap();
        assert_eq!((git(path, &["rev-parse", "HEAD"]), path.join("two.txt").exists()), (commits[3].clone(), true));
        // The first and the third as one, before the second.
        let order = [&commits[0], &commits[2], &commits[1], &commits[3]].map(Clone::clone);
        let entries = plan(&order, &[Reword("both".into()), Fixup, Pick, Pick]);
        let rewritten = repository.rewrite(Some(&base), &entries).unwrap().unwrap();
        assert_eq!((log(path).as_str(), git(path, &["status", "--short"]).as_str()), ("both two four", "M one.txt"));
        assert_eq!(
            git(path, &["show", "--format=%an", "--name-only", "HEAD~2"]).replace('\n', " "),
            "Author one  lines.txt one.txt three.txt"
        );
        assert_eq!(git(path, &["diff", &commits[3], "HEAD"]), "");
        assert_eq!(rewritten.commits[&commits[0]], rewritten.commits[&commits[2]]);
    }

    #[test]
    fn what_does_not_fit_is_left_to_git() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        let base = git(path, &["rev-parse", "HEAD~4"]);
        let head = |path: &Path| git(path, &["rev-parse", "HEAD"]);
        let is_refused = |actions: [RebaseAction; 4]| repository.rewrite(Some(&base), &plan(&commits, &actions)).unwrap().is_none();
        assert!(is_refused([Pick, Edit, Pick, Pick]));
        // A local change where a file has to change.
        std::fs::write(path.join("two.txt"), "mine").unwrap();
        assert!(is_refused([Pick, Drop, Pick, Pick]));
        assert_eq!((head(path), git(path, &["status", "--short"]).as_str()), (commits[3].clone(), "M two.txt"));
        git(path, &["checkout", "-q", "two.txt"]);
        // A commit that changes what another made.
        std::fs::write(path.join("two.txt"), "two again").unwrap();
        git(path, &["commit", "-q", "-am", "again"]);
        let commits: Vec<String> = commits.iter().cloned().chain([head(path)]).collect();
        let entries = plan(&commits, &[Pick, Drop, Pick, Reword("third".into()), Reword("last".into())]);
        assert_eq!(repository.rewrite(Some(&base), &entries).unwrap(), None);
        assert_eq!(head(path), commits[4]);
        // Git stops there, and takes the messages once it goes on.
        assert_eq!(repository.rebase_by(Some(&base), &entries), Err(UpdateFailure::Conflicts));
        std::fs::write(path.join("two.txt"), "solved").unwrap();
        git(path, &["add", "."]);
        repository.rebase_continue().unwrap();
        assert_eq!(git(path, &["log", "--reverse", "--format=%s", "HEAD~4..HEAD"]).replace('\n', " "), "one three third last");
        assert_eq!(git(path, &["log", "-1", "--format=%an"]), "Test");
        assert!(!repository.plan_folder().exists());
    }

    #[test]
    fn git_rebases_as_planned() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        let base = git(path, &["rev-parse", "HEAD~4"]);
        git(path, &["branch", "at-two", &commits[1]]);
        git(path, &["config", "rebase.updateRefs", "true"]);
        let entries = plan(&commits, &[Reword("# first".into()), Reword("it's\n\n# the second".into()), Fixup, Pick]);
        repository.rebase_by(Some(&base), &entries).unwrap();
        assert_eq!(log(path), "# first it's four");
        assert_eq!(git(path, &["log", "-1", "--format=%b|%an", "HEAD~1"]), "# the second\n|Author two");
        assert_eq!(git(path, &["rev-parse", "at-two"]), git(path, &["rev-parse", "HEAD~1"]));
        // The same without git's rebase, down to the first commit.
        let all = repository.commits_after(None).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(repository.commits_to_rebase(None).unwrap().into_iter().map(|commit| commit.hash).collect::<Vec<_>>(), all);
        let actions = [Reword("start".into()), Pick, Pick, Pick, Pick];
        let rewritten = repository.rewrite(None, &plan(&all, &actions)).unwrap().unwrap();
        assert_eq!(git(path, &["log", "--reverse", "--format=%s"]).replace('\n', " "), "start lines # first it's four");
        assert_eq!(git(path, &["rev-parse", "at-two"]), git(path, &["rev-parse", "HEAD~1"]));
        repository.undo_rewriting(&rewritten).unwrap();
        assert_eq!(git(path, &["rev-parse", "at-two"]), git(path, &["rev-parse", "HEAD~1"]));
        assert_eq!(repository.commits_after(None).unwrap(), all);
        // The branch of a commit that is dropped goes to the one before it, or to where its line is.
        let base = &all[1];
        let mut entries = plan(&all[2..], &[Pick, Drop, Pick]);
        let rewritten = repository.rewrite(Some(base), &entries).unwrap().unwrap();
        assert_eq!((log(path).as_str(), git(path, &["rev-parse", "at-two"])), ("lines # first four", git(path, &["rev-parse", "HEAD~1"])));
        repository.undo_rewriting(&rewritten).unwrap();
        assert_eq!(git(path, &["rev-parse", "at-two"]), all[3]);
        entries.insert(0, RebaseEntry { commit: "refs/heads/at-two".into(), action: RebaseAction::UpdateRef });
        repository.rewrite(Some(base), &entries).unwrap().unwrap();
        assert_eq!(git(path, &["rev-parse", "at-two"]), *base);
    }

    #[test]
    fn other_encodings_and_signing_stay() {
        let (dir, repository, commits) = four_commits();
        let path = dir.path();
        std::fs::write(path.join("message"), b"caf\xe9\n").unwrap();
        git(path, &["-c", "i18n.commitEncoding=ISO-8859-1", "commit", "-q", "--allow-empty", "-F", "message"]);
        repository.reword(&commits[3], "fourth").unwrap();
        assert_eq!(git(path, &["log", "-2", "--format=%s"]), "caf\u{e9}\nfourth");
        assert!(git(path, &["cat-file", "commit", "HEAD"]).contains("encoding ISO-8859-1"));
        assert!(!git(path, &["cat-file", "commit", "HEAD~1"]).contains("encoding"));
        // Where commits are signed, new ones that can't be aren't made.
        git(path, &["config", "commit.gpgsign", "true"]);
        git(path, &["config", "gpg.format", "openpgp"]);
        git(path, &["config", "gpg.program", "no-such-program"]);
        let head = git(path, &["rev-parse", "HEAD"]);
        assert!(repository.reword(&commits[0], "first").is_err());
        assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
    }
}
