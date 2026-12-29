//! Commits and rollbacks of any of the changes in repositories with files of odd names that were changed, staged, moved and removed
//! at random: what was chosen is taken, and all else is left as it was. `RUNS=500 cargo test -p jolt-git random_changes` tries more,
//! `SEED=12` one of them again.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rand::prelude::*;

use crate::checkout::Checkout;
use crate::{Change, CommitContent, FileStatus, PartialFile, Repository, StashPopFailure};

const NAMES: &[&str] = &[
    "a.txt",
    "b",
    "conflict.txt",
    "with space.txt",
    " leading",
    "é.txt",
    "日本.rs",
    "folder",
    "folder/a.txt",
    "folder/sub/b.txt",
    "other/c",
    "-n",
    "--all",
    "[a].txt",
    "a,b.txt",
    "#x",
    #[cfg(not(windows))]
    ":(top)a.txt",
    "%41",
    "'q'",
    #[cfg(not(windows))]
    "star*",
    #[cfg(not(windows))]
    "back\\slash",
    #[cfg(not(windows))]
    "\"quoted\"",
    #[cfg(not(windows))]
    "line\nbreak",
    #[cfg(not(windows))]
    "tab\t",
];

/// The files of a commit, of the index or on disk, with what is in them.
pub(crate) type Files = BTreeMap<String, String>;

pub(crate) struct Project {
    folder: tempfile::TempDir,
}

impl Project {
    pub(crate) fn new() -> Self {
        let project = Self { folder: tempfile::tempdir().expect("a folder") };
        project.git(&["init", "-q", "-b", "main"]);
        let settings = [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")];
        settings.iter().for_each(|(key, value)| drop(project.git(&["config", key, value])));
        project.git(&["config", "core.hooksPath", "/dev/null"]);
        // It would go on after a command, and its files come and go while others copy the folder.
        project.git(&["config", "maintenance.auto", "false"]);
        project
    }

    pub(crate) fn root(&self) -> &Path {
        self.folder.path()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git").current_dir(self.root()).args(args).output().expect("git is there");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).expect("text")
    }

    pub(crate) fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("it can be made");
        std::fs::write(path, text).expect("it can be written");
    }

    pub(crate) fn on_disk(&self) -> Files {
        let mut files = Files::new();
        let mut folders = vec![self.root().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("a folder") {
                let path = entry.expect("an entry").path();
                let name = path.strip_prefix(self.root()).expect("inside").to_str().expect("text").replace(std::path::MAIN_SEPARATOR, "/");
                if name == ".git" {
                    continue;
                } else if path.is_dir() {
                    folders.push(path);
                } else {
                    files.insert(name, std::fs::read_to_string(path).expect("a text"));
                }
            }
        }
        files
    }

    /// The files that a listing names with their blobs.
    fn blobs(&self, listing: &str) -> Files {
        let of_line = |line: &str| {
            let (info, name) = line.split_once('\t').expect("a name");
            (info.split(' ').find(|part| part.len() == 40).expect("a blob").to_owned(), name.to_owned())
        };
        let (blobs, names): (Vec<_>, Vec<_>) = listing.split('\0').filter(|line| !line.is_empty()).map(of_line).unzip();
        let mut command = Command::new("git");
        command.current_dir(self.root()).args(["cat-file", "--batch"]).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut git = command.spawn().expect("git is there");
        let mut asked = git.stdin.take().expect("it is piped");
        let asks = std::thread::spawn(move || asked.write_all((blobs.join("\n") + "\n").as_bytes()));
        let output = git.wait_with_output().expect("it ends").stdout;
        asks.join().expect("it ends").expect("it is read");
        // Each has a line with its size before it, and a line break after it.
        let mut rest = output.as_slice();
        let of_name = |name| {
            let line = rest.iter().position(|byte| *byte == b'\n').expect("a line");
            let size: usize =
                std::str::from_utf8(&rest[..line]).ok().and_then(|line| line.rsplit(' ').next()?.parse().ok()).expect("a size");
            let text = String::from_utf8(rest[line + 1..][..size].to_vec()).expect("text");
            rest = &rest[line + size + 2..];
            (name, text)
        };
        names.into_iter().map(of_name).collect()
    }

    pub(crate) fn head(&self) -> Files {
        self.blobs(&self.git(&["ls-tree", "-r", "-z", "HEAD"]))
    }

    pub(crate) fn index(&self) -> Files {
        self.blobs(&self.git(&["ls-files", "-s", "-z"]))
    }

    fn remove_empty_folders(&self) {
        ["folder/sub", "folder", "other"].iter().for_each(|folder| drop(std::fs::remove_dir(self.root().join(folder))));
    }

    /// Something a user does to a file.
    fn change(&self, random: &mut StdRng) -> String {
        let files = self.on_disk();
        let there: Vec<&String> = files.keys().collect();
        let name = *NAMES.choose(random).expect("a name");
        // No file where a folder is, and the other way round.
        let is_free =
            !self.root().join(name).exists() && !Path::new(name).ancestors().skip(1).any(|folder| self.root().join(folder).is_file());
        match (random.random_range(0..6), there.choose(random)) {
            (0, _) if is_free => {
                self.write(name, &text(random));
                format!("new {name:?}")
            }
            (1, Some(old)) => {
                std::fs::remove_file(self.root().join(old)).expect("it is there");
                self.remove_empty_folders();
                format!("removed {old:?}")
            }
            (2, Some(old)) if is_free => {
                std::fs::create_dir_all(self.root().join(name).parent().expect("a folder")).expect("it can be made");
                std::fs::rename(self.root().join(old), self.root().join(name)).expect("it is there");
                self.remove_empty_folders();
                self.git(&["--literal-pathspecs", "add", "-A", "--", "."]);
                format!("moved {old:?} to {name:?}, and staged all")
            }
            (3, Some(old)) => {
                self.git(&["--literal-pathspecs", "add", "-A", "--", old]);
                format!("staged {old:?}")
            }
            (_, Some(old)) => {
                let lines = files[*old].split_inclusive('\n').map(|line| if random.random_bool(0.2) { "changed\n" } else { line });
                let text = lines.collect::<String>() + "more\n";
                self.write(old, &text);
                format!("changed {old:?}")
            }
            _ => "nothing".into(),
        }
    }
}

/// Files that can be there together.
fn some_names(random: &mut StdRng) -> Vec<&'static str> {
    let mut names: Vec<&str> = NAMES.choose_multiple(random, 8).copied().collect();
    if names.contains(&"folder") {
        names.retain(|name| !name.starts_with("folder/"));
    }
    names
}

pub(crate) fn text(random: &mut StdRng) -> String {
    (0..random.random_range(1..12)).map(|_| format!("{}\n", random.random_range(0..1000))).collect()
}

/// `RUNS` or `SEED`, if it was given.
pub(crate) fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

/// A path as git and [`Files`] name it.
fn name(path: &Path) -> String {
    path.to_str().expect("text").replace(std::path::MAIN_SEPARATOR, "/")
}

/// Both of a change's paths, without the old one if another change is about it.
fn paths_of(change: &Change) -> impl Iterator<Item = &PathBuf> {
    change.old_path.iter().chain([&change.path])
}

#[test]
fn takes_what_was_chosen() {
    let first = number("SEED", 0);
    for seed in first..first + number("RUNS", 12) {
        let mut random = StdRng::seed_from_u64(seed);
        let random = &mut random;
        let project = Project::new();
        project.write("base", &text(random));
        for name in some_names(random) {
            project.write(name, &text(random));
        }
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "-m", "first"]);
        let done: Vec<String> = (0..random.random_range(1..8)).map(|_| project.change(random)).collect();
        let repository = Repository::discover(&project.root().join("base")).expect("it is one");
        let status = repository.status(false).expect("a status");
        let told = |what: &str| format!("seed {seed}, {what}: {done:?}\n{status:?}");
        let (head, index, disk) = (project.head(), project.index(), project.on_disk());

        // The status tells all that differs from the last commit.
        let mut differing: Vec<&String> = head.keys().chain(disk.keys()).filter(|name| head.get(*name) != disk.get(*name)).collect();
        differing.sort();
        differing.dedup();
        let told_paths = status.changes.iter().flat_map(paths_of).chain(&status.unversioned).map(|path| name(path)).collect::<Vec<_>>();
        for differs in &differing {
            assert!(told_paths.contains(differs), "{differs:?} isn't told, {}", told("status"));
        }

        if let Some((file, text)) = head.iter().choose(random) {
            let found =
                repository.file_content("HEAD", &project.root().join(file)).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            assert_eq!(found.as_ref().ok(), Some(text), "{file:?} in the last commit, {}", told("content"));
        }

        let chosen: Vec<&Change> = status.changes.iter().filter(|_| random.random_bool(0.6)).collect();
        let is_chosen = |file: &str| chosen.iter().any(|change| paths_of(change).any(|path| name(path) == file));
        if random.random() {
            let new: Vec<PathBuf> = status.unversioned.iter().filter(|_| random.random_bool(0.4)).cloned().collect();
            if chosen.is_empty() && new.is_empty() {
                continue;
            }
            repository.add(&new).expect("they can be added");
            // As the Commit view does: some of the files in part, the others whole.
            let is_partly = |change: &&&Change| change.status == FileStatus::Modified && seed % 3 == 0;
            let part = |change: &&Change| PartialFile {
                path: project.root().join(&change.path),
                old_path: change.old_path.as_ref().map(|path| project.root().join(path)),
                content: format!("a part of {}\n", name(&change.path)).into_bytes(),
            };
            let parts: Vec<PartialFile> = chosen.iter().filter(is_partly).map(part).collect();
            let mut content = CommitContent { files: new.clone(), parts: parts.clone(), ..Default::default() };
            chosen.iter().filter(|change| !is_partly(change)).for_each(|change| content.add(change));
            repository.commit("second", &content, false).unwrap_or_else(|error| panic!("{error:?}, {}", told("commit")));

            let is_new = |file: &str| new.iter().any(|path| name(path) == file);
            let mut expected = head.clone();
            expected.retain(|file, _| !is_chosen(file));
            // A new file at the path that a chosen one left is taken only if it is chosen, too.
            let is_left_out = |file: &str| !is_new(file) && status.unversioned.iter().any(|path| name(path) == file);
            for (file, text) in disk.iter().filter(|(file, _)| (is_chosen(file) || is_new(file)) && !is_left_out(file)) {
                expected.insert(file.clone(), text.clone());
            }
            for part in &parts {
                let file = name(part.path.strip_prefix(project.root()).expect("inside"));
                expected.insert(file, String::from_utf8(part.content.clone()).expect("text"));
            }
            assert_eq!(project.head(), expected, "{}", told(&format!("commit of {chosen:?} and {new:?}, parts {}", parts.len())));
            assert_eq!(project.on_disk(), disk, "{}", told("the disk after a commit"));
            let left = |files: Files| files.into_iter().filter(|(file, _)| !is_chosen(file) && !is_new(file)).collect::<Files>();
            assert_eq!(left(project.index()), left(index), "{}", told("what was staged and not chosen"));
        } else {
            let deletes = random.random();
            let changes: Vec<Change> = chosen.iter().map(|change| (*change).clone()).collect();
            repository.rollback(&changes, deletes).unwrap_or_else(|error| panic!("{error:?}, {}", told("rollback")));
            let mut expected = disk.clone();
            for change in &chosen {
                let is_added = change.status == FileStatus::Added && change.old_path.is_none();
                if !is_added || deletes {
                    expected.remove(&name(&change.path));
                }
                for file in paths_of(change).map(|path| name(path)) {
                    if let Some(text) = head.get(&file) {
                        expected.insert(file, text.clone());
                    }
                }
            }
            assert_eq!(project.on_disk(), expected, "{}", told(&format!("rollback of {chosen:?}, deleting {deletes}")));
        }
    }
}

/// Switching to another branch with the local changes stashed (`GitPreservingProcess`): they are there afterwards, or still in the
/// stash.
#[test]
fn stashed_changes_come_back() {
    let first = number("SEED", 0);
    let mut outcomes = BTreeMap::new();
    for seed in first..first + number("RUNS", 12) {
        let mut random = StdRng::seed_from_u64(seed);
        let random = &mut random;
        let project = Project::new();
        for name in some_names(random) {
            project.write(name, &text(random));
        }
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "-m", "first"]);
        project.git(&["checkout", "-q", "-b", "other"]);
        (0..random.random_range(0..4)).for_each(|_| drop(project.change(random)));
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "--allow-empty", "-m", "other"]);
        let other = project.head();
        project.git(&["checkout", "-q", "main"]);
        let done: Vec<String> = (0..random.random_range(1..6)).map(|_| project.change(random)).collect();

        let repository = Repository::discover(project.root()).expect("it is one");
        let status = repository.status(false).expect("a status");
        let told = |what: &str| format!("seed {seed}, {what}: {done:?}\n{status:?}");
        let (head, index, disk) = (project.head(), project.index(), project.on_disk());
        let saved = repository.stash_save("mine").unwrap_or_else(|error| panic!("{error:?}, {}", told("stash")));
        assert_eq!(saved, !status.changes.is_empty(), "{}", told("whether there was anything"));
        assert_eq!(repository.stash_list().expect("a list").len(), usize::from(saved), "{}", told("the stash"));
        let is_new = |file: &String| status.unversioned.iter().any(|path| name(path) == *file);
        // A new file where a moved one was is in the stash, too, or where a folder was, and one in a folder where a file was.
        let is_in_the_way = |file: &str| head.keys().any(|old| Path::new(old).starts_with(file) || Path::new(file).starts_with(old));
        let stays = |file: &String| is_new(file) && !is_in_the_way(file);
        let mut clean: Files = disk.iter().filter(|(file, _)| stays(file)).map(|(file, text)| (file.clone(), text.clone())).collect();
        clean.extend(head.clone());
        if saved {
            assert_eq!(project.on_disk(), clean, "{}", told("the disk without the changes"));
        } else {
            continue;
        }
        // New files can be in the way, then the branch stays.
        let target = Checkout::Reference("other".into());
        let has_moved = repository.checkout(&target, false).is_ok();
        let there = if has_moved { &other } else { &head };
        let between = project.on_disk();
        let with_index = random.random();
        let result = repository.unstash(None, true, with_index);
        let has_conflicts =
            || repository.status(false).expect("a status").changes.iter().any(|change| change.status == FileStatus::Conflict);
        let outcome = match result {
            Ok(()) => {
                assert!(!has_conflicts(), "{}", told("no conflict"));
                assert!(repository.stash_list().expect("a list").is_empty(), "{}", told("the stash is used up"));
                // What the other branch didn't change is as it was, and as it was staged. Git also follows files that were moved.
                let now = project.on_disk();
                let is_plain = |change: &Change| change.status == FileStatus::Modified && change.old_path.is_none();
                let has_come = |file: &String| {
                    status.changes.iter().any(|change| !is_plain(change) && paths_of(change).any(|path| name(path) == *file))
                };
                let is_same = |file: &&String| head.get(*file) == there.get(*file) && !(has_moved && has_come(file));
                for file in head.keys().chain(disk.keys()).filter(is_same) {
                    assert_eq!(now.get(file), disk.get(file), "{file:?}, {}", told("brought back"));
                }
                if with_index {
                    let staged = project.index();
                    for file in
                        head.keys().chain(index.keys()).filter(is_same).filter(|file| !is_in_the_way(file) || head.contains_key(*file))
                    {
                        assert_eq!(staged.get(file), index.get(file), "{file:?}, {}", told("staged again"));
                    }
                }
                "brought back"
            }
            Err(StashPopFailure::Conflicts) => {
                assert!(has_conflicts(), "{}", told("a conflict"));
                "conflicts"
            }
            Err(failure) => {
                assert_eq!(project.on_disk(), between, "{failure:?}, {}", told("nothing has happened"));
                "refused"
            }
        };
        if outcome != "brought back" {
            assert_eq!(repository.stash_list().expect("a list").len(), 1, "{}", told("they are still in the stash"));
        }
        *outcomes.entry((outcome, has_moved)).or_insert(0) += 1;
    }
    println!("{outcomes:?}");
}

/// A file that was made anew where a moved or removed one was goes into the commit only if it is chosen itself.
#[test]
fn a_new_file_at_an_old_path_is_another_one() {
    let project = Project::new();
    project.write("moved", "1\n2\n3\n");
    project.write("removed", "removed\n");
    project.git(&["add", "-A"]);
    project.git(&["commit", "-q", "-m", "first"]);
    project.git(&["mv", "moved", "to"]);
    project.git(&["rm", "-q", "removed"]);
    project.write("moved", "new\n");
    project.write("removed", "new\n");
    let repository = Repository::discover(project.root()).expect("it is one");
    let status = repository.status(false).expect("a status");
    assert_eq!(status.unversioned, ["moved", "removed"].map(PathBuf::from));
    let mut content = CommitContent::default();
    status.changes.iter().for_each(|change| content.add(change));
    repository.commit("second", &content, false).expect("a commit");
    assert_eq!(project.head(), Files::from([("to".into(), "1\n2\n3\n".into())]));
    assert_eq!(repository.status(false).expect("a status").unversioned, status.unversioned);

    content.files.push("moved".into());
    content.removed.push("to".into());
    repository.commit("third", &content, false).expect("a commit");
    assert_eq!(project.head().into_keys().collect::<Vec<_>>(), ["moved", "to"]);
}

/// Git deletes these without saving them.
#[test]
fn stashes_what_took_the_place_of_a_folder_or_a_file() {
    let project = Project::new();
    project.write("folder/a", "old\n");
    project.write("file", "old\n");
    project.write("same", "old\n");
    project.git(&["add", "-A"]);
    project.git(&["commit", "-q", "-m", "first"]);
    project.git(&["rm", "-q", "-r", "folder", "file"]);
    project.git(&["rm", "-q", "--cached", "same"]);
    project.write(".gitignore", "ignored\nsame\n");
    ["folder", "file/a", "file/ignored", "same", "ignored"].iter().for_each(|file| project.write(file, "mine\n"));
    let disk = project.on_disk();
    let repository = Repository::discover(project.root()).expect("it is one");
    let stash: [&dyn Fn(); 3] = [
        &|| assert!(repository.stash_save("mine").expect("it is stashed")),
        &|| repository.stash_push(false, true, "").expect("it is stashed"),
        &|| repository.stash().expect("it is stashed"),
    ];
    for stash in stash {
        stash();
        assert_eq!(project.on_disk().get("folder/a").map(String::as_str), Some("old\n"));
        repository.unstash(None, true, false).expect("it is brought back");
        assert_eq!(project.on_disk(), disk);
    }
}

/// `addCaseOnlyRenamesToIndex`: where a file system takes both names for the same file, too.
#[test]
fn a_file_with_another_case() {
    let project = Project::new();
    project.write("Name.txt", "1\n2\n3\n");
    project.write("other", "1\n");
    project.git(&["add", "-A"]);
    project.git(&["commit", "-q", "-m", "first"]);
    project.git(&["mv", "Name.txt", "name.txt"]);
    project.write("name.txt", "1\n2\n4\n");
    project.write("other", "2\n");
    let repository = Repository::discover(project.root()).expect("it is one");
    let changes = repository.status(false).expect("a status").changes;
    let renamed = changes.iter().find(|change| change.old_path.is_some()).expect("it was renamed");
    let mut content = CommitContent::default();
    content.add(renamed);
    repository.commit("second", &content, false).expect("a commit");
    assert_eq!(project.head(), Files::from([("name.txt".into(), "1\n2\n4\n".into()), ("other".into(), "1\n".into())]));
    assert_eq!(repository.status(false).expect("a status").changes.len(), 1);
}

/// Git itself refuses to commit some of the files while it picks a commit (`--only`).
#[test]
fn some_files_of_a_cherry_pick() {
    let project = Project::new();
    let commit = |texts: [&str; 2], message: &str| {
        ["a", "b"].iter().zip(texts).for_each(|(file, text)| project.write(file, text));
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "-m", message]);
    };
    commit(["1\n", "1\n"], "first");
    project.git(&["checkout", "-q", "-b", "side"]);
    commit(["side\n", "side\n"], "side");
    project.git(&["checkout", "-q", "main"]);
    commit(["main\n", "main\n"], "main");
    let picked = Command::new("git").current_dir(project.root()).args(["cherry-pick", "side"]).output().expect("git is there");
    assert!(!picked.status.success());
    let repository = Repository::discover(project.root()).expect("it is one");
    project.write("a", "both\n");
    repository.commit("a", &CommitContent { files: vec!["a".into()], ..Default::default() }, false).expect("a commit");
    assert_eq!(project.head(), Files::from([("a".into(), "both\n".into()), ("b".into(), "main\n".into())]));
    // The other one is still in conflict.
    let records = repository.status_of(Path::new("b")).expect("a status");
    assert!(records.iter().all(|record| record.is_conflicted()) && !records.is_empty(), "{records:?}");
}

/// More files than one command can be told of on Windows, some of them ignored and in version control all the same.
#[test]
fn many_files() {
    let project = Project::new();
    let files: Vec<String> = (0..700).map(|number| format!("a folder with a long name/a file with a long name {number:04}.txt")).collect();
    project.write(".gitignore", "*00.txt\n");
    files.iter().for_each(|file| project.write(file, "1\n"));
    project.git(&["add", "-A", "-f"]);
    project.git(&["commit", "-q", "-m", "first"]);
    let repository = Repository::discover(project.root()).expect("it is one");
    let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let changes = || repository.status(false).expect("a status").changes;
    let staged = || project.git(&["diff", "--cached", "--name-only"]).lines().count();

    files.iter().for_each(|file| project.write(file, "2\n"));
    repository.add(&paths).expect("they can be staged");
    assert_eq!(staged(), 700);
    repository.reset(&paths).expect("they can be taken back");
    assert_eq!((staged(), changes().len()), (0, 700));
    let mut content = CommitContent::default();
    changes().iter().for_each(|change| content.add(change));
    repository.commit("second", &content, false).expect("a commit");
    assert!(project.head().iter().all(|(file, text)| file == ".gitignore" || text == "2\n"));

    files.iter().for_each(|file| project.write(file, "3\n"));
    repository.add(&paths).expect("they can be staged");
    files.iter().for_each(|file| project.write(file, "4\n"));
    assert_eq!(changes().len(), 700);
    repository.revert_unstaged(&paths).expect("they can be reverted");
    assert_eq!(project.on_disk()[&files[1]], "3\n");
    repository.rollback(&changes(), false).expect("they can be rolled back");
    assert_eq!((project.on_disk()[&files[1]].as_str(), changes().len()), ("2\n", 0));

    files.iter().for_each(|file| std::fs::remove_file(project.root().join(file)).expect("it is there"));
    let mut content = CommitContent::default();
    changes().iter().for_each(|change| content.add(change));
    repository.commit("third", &content, false).expect("a commit");
    assert_eq!(project.head().into_keys().collect::<Vec<_>>(), [".gitignore"]);
}
