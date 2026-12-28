//! Commits rewritten by random plans, and by git's rebase in a copy of the repository: both have to make the same ones. Local
//! changes stay, and taking it back brings back what was. `RUNS=500 cargo test -p jolt-git random_rewriting` tries more, `SEED=12` one
//! of them again.

use std::path::Path;

use rand::prelude::*;

use crate::random_changes::{Project, number, text};
use crate::{RebaseAction, RebaseEntry, Repository};

const MESSAGES: &[&str] = &["short", "with a body\n\nand  its lines\n- one\n", "# like a comment", "it's $HOME \"quoted\" `x`", "é 日本"];
const FILES: &[&str] = &["a", "b", "folder/c", "folder/d e", "é"];

impl Project {
    /// What the commits of the current branch and of all others are, without their hashes and the times they were made at.
    fn history(&self) -> Vec<String> {
        let format = "--format=%T|%an|%ae|%ad|%cn|%B";
        let branches = self.git(&["for-each-ref", "--format=%(refname)", "refs/heads"]);
        let of_branch = |branch: &str| format!("{branch}: {}", self.git(&["log", format, "--date=raw", branch, "--"]));
        branches.lines().map(of_branch).collect()
    }

    fn commit_something(&self, random: &mut StdRng) {
        for _ in 0..random.random_range(1..3) {
            let files = self.on_disk();
            let there: Vec<&String> = files.keys().collect();
            let (name, old) = (*FILES.choose(random).expect("a name"), there.choose(random));
            match (random.random_range(0..8), old) {
                (0, _) if !files.contains_key(name) => self.write(name, &text(random)),
                (1, Some(old)) if there.len() > 1 => std::fs::remove_file(self.root().join(old)).expect("it is there"),
                (2, Some(old)) if !files.contains_key(name) => {
                    let text = files[*old].clone();
                    std::fs::remove_file(self.root().join(old)).expect("it is there");
                    self.write(name, &text);
                }
                (_, Some(old)) => {
                    let mut lines: Vec<String> = files[*old].split_inclusive('\n').map(str::to_owned).collect();
                    let at = random.random_range(0..=lines.len());
                    let end = (at + random.random_range(0..2)).min(lines.len());
                    lines.splice(at..end, [format!("{}\n", random.random_range(0..1000))]);
                    self.write(old, &lines.concat());
                }
                _ => {}
            }
        }
        self.git(&["add", "-A"]);
        let message = MESSAGES.choose(random).expect("a message");
        let author = format!("--author=Author {n} <a{n}@example.com>", n = random.random_range(0..4));
        let date = format!("--date=@{} +0600", 1_600_000_000 + random.random_range(0..1_000_000));
        self.git(&["commit", "-q", "--allow-empty", "--cleanup=verbatim", "-m", message, &author, &date]);
    }
}

fn copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("it can be made");
    for entry in std::fs::read_dir(from).expect("a folder") {
        let path = entry.expect("an entry").path();
        let target = to.join(path.file_name().expect("a name"));
        if path.is_dir() {
            copied(&path, &target);
        } else {
            std::fs::copy(&path, target).expect("it can be copied");
        }
    }
}

#[test]
fn makes_what_git_makes() {
    let first = number("SEED", 0);
    let (mut made, mut left_to_git, mut needless) = (0, 0, 0);
    for seed in first..first + number("RUNS", 3) {
        let mut random = StdRng::seed_from_u64(seed);
        let random = &mut random;
        let project = Project::new();
        FILES[..3].iter().for_each(|name| project.write(name, &(0..12).map(|line| format!("line {line}\n")).collect::<String>()));
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "-m", "first"]);
        project.git(&["config", "rebase.updateRefs", if random.random() { "true" } else { "false" }]);
        for number in 0..random.random_range(2..7) {
            project.commit_something(random);
            if random.random_bool(0.3) {
                project.git(&["branch", &format!("at-{number}")]);
            }
        }
        let repository = Repository::discover(project.root()).expect("it is one");
        let all = repository.commits_after(None).expect("commits");
        // Down to the first one in some of them.
        let base = random.random_bool(0.85).then(|| all[random.random_range(0..all.len() - 1)].clone());
        let mut commits = repository.commits_after(base.as_deref()).expect("commits");
        if random.random_bool(0.4) {
            let at = random.random_range(0..commits.len());
            let commit = commits.remove(at);
            commits.insert(random.random_range(0..=commits.len()), commit);
        }
        let mut entries: Vec<RebaseEntry> = Vec::new();
        for commit in commits {
            let has_one = entries.iter().any(|entry| entry.action != RebaseAction::Drop);
            let action = match random.random_range(0..10) {
                0 | 1 => RebaseAction::Reword(MESSAGES.choose(random).expect("a message").to_string()),
                2 | 3 if has_one => RebaseAction::Fixup,
                4 => RebaseAction::Drop,
                _ => RebaseAction::Pick,
            };
            entries.push(RebaseEntry { commit, action });
        }

        let twin = Project::new();
        std::fs::remove_dir_all(twin.root().join(".git")).expect("it is there");
        copied(project.root(), twin.root());
        // Local changes, which git's rebase doesn't allow.
        for name in FILES.choose_multiple(random, 2) {
            if random.random_bool(0.3) {
                project.write(name, "mine\n");
                if random.random() {
                    project.git(&["add", name]);
                }
            }
        }
        let state = || (project.git(&["rev-parse", "HEAD"]), project.history(), project.index(), project.on_disk());
        let (before, status) = (state(), project.git(&["status", "--porcelain", "-z"]));
        let head = project.head();
        let told = || format!("seed {seed}, after {base:?}: {entries:#?}\nlocal changes: {status:?}");

        let rewritten = repository.rewrite(base.as_deref(), &entries).unwrap_or_else(|error| panic!("{error:?}, {}", told()));
        let by_git = Repository::discover(twin.root()).expect("it is one").rebase_by(base.as_deref(), &entries);
        let Some(rewritten) = rewritten else {
            assert_eq!(state(), before, "nothing has happened, {}", told());
            left_to_git += 1;
            needless += usize::from(by_git.is_ok() && status.is_empty());
            continue;
        };
        made += 1;
        assert!(by_git.is_ok(), "git: {by_git:?}, {}", told());
        assert_eq!(project.history(), twin.history(), "{}", told());
        // Files without local changes are as in the new commit, the others as they were.
        let new_head = project.head();
        let with_mine = |mut files: crate::random_changes::Files, mine: &crate::random_changes::Files| {
            for name in head.keys().chain(mine.keys()) {
                match mine.get(name) {
                    now if now == head.get(name) => {}
                    Some(text) => drop(files.insert(name.clone(), text.clone())),
                    None => drop(files.remove(name)),
                }
            }
            files
        };
        assert_eq!(project.index(), with_mine(new_head.clone(), &before.2), "what is staged, {}", told());
        assert_eq!(project.on_disk(), with_mine(new_head, &before.3), "the disk, {}", told());
        repository.undo_rewriting(&rewritten).unwrap_or_else(|error| panic!("{error:?}, {}", told()));
        assert_eq!(state(), before, "taken back, {}", told());

        // Another message for any commit.
        let commit = all.choose(random).expect("a commit");
        repository.reword(commit, "another\n\nmessage").unwrap_or_else(|error| panic!("{error:?}, {}", told()));
        assert_eq!((project.index(), project.on_disk()), (before.2, before.3), "with another message, {}", told());
        let messages =
            |hashes: &[String]| hashes.iter().map(|hash| project.git(&["log", "-1", "--format=%T|%an|%ad|%B", hash])).collect::<Vec<_>>();
        let mut expected = messages(&all);
        let at = all.iter().position(|hash| hash == commit).expect("it is there");
        expected[at] = format!("{}|another\n\nmessage\n\n", expected[at].splitn(4, '|').take(3).collect::<Vec<_>>().join("|"));
        assert_eq!(messages(&repository.commits_after(None).expect("commits")), expected, "with another message, {}", told());
    }
    println!("made {made}, left to git {left_to_git}, of those {needless} without a need");
}
