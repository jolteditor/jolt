// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/history/GitLogUtil.java (readTimedCommits, collectMetadata)
// - plugins/git4idea/backend/src/log/GitLogProvider.kt (readFirstBlock, readAllHashes, getGitLogParameters)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/UserNameRegex.java

//! Reading the log of a repository with any number of commits: the last ones with their messages, of all others only what a graph
//! needs, and those that a filter lets through.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fmt;

use crate::{Commit, Error, LOG_ALL, Progress, Repository, Result, literal, run_with_input};

/// The longest hash's bytes (SHA-256).
const LONGEST: usize = 32;

/// A commit's hash in little room (`HashImpl`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommitHash {
    bytes: [u8; LONGEST],
    length: u8,
}

impl CommitHash {
    /// Reads a whole hash, an even number of hexadecimal digits.
    pub fn parse(text: &str) -> Option<Self> {
        Self::parse_bytes(text.as_bytes())
    }

    fn parse_bytes(text: &[u8]) -> Option<Self> {
        if text.is_empty() || text.len() % 2 != 0 || text.len() > 2 * LONGEST {
            return None;
        }
        let digit = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
        let mut bytes = [0; LONGEST];
        for (byte, digits) in bytes.iter_mut().zip(text.chunks(2)) {
            *byte = digit(digits[0])? << 4 | digit(digits[1])?;
        }
        Some(Self { bytes, length: (text.len() / 2) as u8 })
    }

    /// One of these bytes.
    pub fn from_bytes(hash: &[u8]) -> Option<Self> {
        let mut bytes = [0; LONGEST];
        bytes.get_mut(..hash.len()).filter(|_| !hash.is_empty())?.copy_from_slice(hash);
        Some(Self { bytes, length: hash.len() as u8 })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.length)]
    }

    /// Whether it starts with these hexadecimal digits, in either case.
    pub fn starts_with(&self, digits: &str) -> bool {
        let digit = |index: usize| {
            let byte = self.as_bytes().get(index / 2)?;
            Some(if index % 2 == 0 { byte >> 4 } else { byte & 0xF })
        };
        digits.chars().enumerate().all(|(index, asked)| digit(index).is_some_and(|digit| asked.to_digit(16) == Some(u32::from(digit))))
    }
}

impl fmt::Display for CommitHash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.as_bytes().iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for CommitHash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A commit without its message (`TimedVcsCommit`).
pub struct TimedCommit<'a> {
    pub hash: CommitHash,
    pub parents: &'a [CommitHash],
    /// When it was committed, in seconds since the epoch.
    pub time: i64,
    pub author: &'a str,
    pub author_email: &'a str,
}

/// The log's last commits.
#[derive(Debug, Default)]
pub struct RecentCommits {
    /// The newest first, each before its parents.
    pub commits: Vec<Commit>,
    /// Whether there are no others.
    pub are_all: bool,
}

/// Which commits to look for (`VcsLogFilterCollection` as git understands it).
#[derive(Clone, Debug, Default)]
pub struct LogQuery {
    /// Branches, hashes and ranges to start from; all references where there are none.
    pub starts: Vec<String>,
    /// Committed at or after and before, in milliseconds since the epoch.
    pub after: Option<i64>,
    pub before: Option<i64>,
    /// What the message has to have.
    pub text: Option<QueryText>,
    /// Names and emails of authors, one of whom made the commit.
    pub authors: Vec<(String, String)>,
    /// Files and folders of which it changes one, from the root.
    pub paths: Vec<String>,
    /// Whether only the first parents of merges are followed, and whether merges themselves are left out.
    pub first_parents: bool,
    pub no_merges: bool,
    /// The most commits to find.
    pub limit: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct QueryText {
    pub text: String,
    pub is_regex: bool,
    pub match_case: bool,
}

impl LogQuery {
    /// `getGitLogParameters`, without the paths.
    fn arguments(&self) -> Vec<String> {
        let mut arguments = if self.starts.is_empty() { LOG_ALL.map(str::to_owned).to_vec() } else { self.starts.clone() };
        let time = |name: &str, millis: i64| format!("--{name}=@{} +0000", millis.div_euclid(1000));
        arguments.extend(self.after.map(|after| time("after", after)));
        arguments.extend(self.before.map(|before| time("before", before)));
        let is_regex = self.text.as_ref().is_none_or(|text| text.is_regex);
        arguments.extend(self.text.as_ref().map(|text| format!("--grep={}", text.text)));
        arguments.push(if is_regex { "--extended-regexp" } else { "--fixed-strings" }.to_owned());
        if !self.text.as_ref().is_some_and(|text| text.match_case) {
            arguments.push("--regexp-ignore-case".to_owned());
        }
        let authors = self.authors.iter().map(|(name, email)| match (name.is_empty(), email.is_empty()) {
            (_, true) => name.clone(),
            (true, false) => format!("<{email}>"),
            (false, false) => format!("{name} <{email}>"),
        });
        if is_regex {
            let authors: Vec<String> = authors.map(|author| whole_name(&author)).collect();
            arguments.extend((!authors.is_empty()).then(|| format!("--author={}", authors.join("|"))));
        } else {
            arguments.extend(authors.map(|author| format!("--author={}", author.replace('\\', "\\\\"))));
        }
        arguments.extend(self.limit.map(|limit| format!("--max-count={limit}")));
        arguments.extend(self.first_parents.then(|| "--first-parent".to_owned()));
        arguments.extend(self.no_merges.then(|| "--max-parents=1".to_owned()));
        if !self.paths.is_empty() {
            arguments.extend(["--full-history", "--simplify-merges"].map(str::to_owned));
        }
        arguments
    }
}

/// An expression for a name (`UserNameRegex.EXTENDED_INSTANCE`).
fn whole_name(name: &str) -> String {
    let mut expression = String::from("^");
    for ch in name.chars() {
        if "\\.^$*+-?()[]{}|".contains(ch) {
            expression.push('\\');
        }
        expression.push(ch);
    }
    expression.push('$');
    expression
}

/// Whether git says that there are no commits yet.
fn has_no_commits(error: &Error) -> bool {
    ["does not have any commits", "unknown revision", "bad revision 'HEAD'"].iter().any(|text| error.0.contains(text))
}

impl Repository {
    /// The last commits that references lead to, as many as `count` (`readFirstBlock`). Git tells twice as many without looking at
    /// all others first, and they are sorted here.
    pub fn recent_commits(&self, count: usize) -> Result<RecentCommits> {
        let limit = format!("--max-count={}", count * 2);
        // Tags take long where there are many, and rarely are all that leads to a commit.
        let mut commits = self.log_with(&["HEAD", "--branches", "--remotes", &limit])?;
        if commits.len() < count * 2 {
            commits = self.log_with(&[&LOG_ALL[..], &[&limit]].concat())?;
        }
        let are_all = commits.len() < count * 2;
        let mut commits = sorted(commits);
        if !are_all {
            commits.truncate(count);
        }
        Ok(RecentCommits { commits, are_all })
    }

    /// The commits that `starts` lead to, as many as `count`, sorted alike.
    pub fn commits_from(&self, starts: &[String], count: usize) -> Result<Vec<Commit>> {
        let limit = format!("--max-count={count}");
        let arguments: Vec<&str> = starts.iter().map(String::as_str).chain([limit.as_str(), "--"]).collect();
        self.log_with(&arguments).map(sorted)
    }

    /// Tells `each` every commit that references lead to, the newest first and each before its parents (`readAllHashes`). Whether
    /// it told all: it stops once `progress` is cancelled.
    pub fn read_all_commits(&self, progress: &Progress, mut each: impl FnMut(TimedCommit)) -> Result<bool> {
        let mut command = self.git();
        command.args(["log", "--encoding=UTF-8", "--format=%H %P%x1f%ct%x1f%an%x1f%ae", "--date-order"]).args(LOG_ALL).arg("--");
        let mut parents = Vec::new();
        let line = |line: &[u8]| {
            let mut fields = line.split(|byte| *byte == 0x1F);
            let mut hashes = fields.next().unwrap_or_default().split(|byte| *byte == b' ').filter_map(CommitHash::parse_bytes);
            let Some(hash) = hashes.next() else { return };
            parents.clear();
            parents.extend(hashes);
            let mut text = || String::from_utf8_lossy(fields.next().unwrap_or_default());
            let (time, author, author_email) = (text(), text(), text());
            each(TimedCommit { hash, parents: &parents, time: time.parse().unwrap_or(0), author: &author, author_email: &author_email });
        };
        let output = progress.lines(&mut command, line).map_err(|error| Error(format!("cannot run git: {error}")))?;
        let Some(output) = output else { return Ok(false) };
        match Self::checked(output) {
            Err(error) if !has_no_commits(&error) => Err(error),
            _ => Ok(true),
        }
    }

    /// The commits with these hashes (`collectMetadata`), without those that git doesn't have.
    pub fn commits_with(&self, hashes: &[CommitHash]) -> Result<Vec<Commit>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let mut command = self.log_command();
        command.args(["--no-walk", "--ignore-missing", "--stdin"]);
        let input: String = hashes.iter().map(|hash| format!("{hash}\n")).collect();
        let output = Self::checked(run_with_input(&mut command, input)?)?;
        Ok(Commit::parse_all(&String::from_utf8_lossy(&output.stdout)))
    }

    /// The commits that `query` lets through, the newest first (`getCommitsMatchingFilter`); none once `progress` is cancelled.
    pub fn find_commits(&self, query: &LogQuery, progress: &Progress) -> Result<Option<Vec<CommitHash>>> {
        let mut command = self.git();
        command.args(["-c", "log.mailmap=false", "log", "--encoding=UTF-8", "--format=%H"]).args(query.arguments()).arg("--");
        command.args(query.paths.iter().map(literal));
        let mut found = Vec::new();
        let output = progress.lines(&mut command, |line| found.extend(CommitHash::parse_bytes(line)));
        let Some(output) = output.map_err(|error| Error(format!("cannot run git: {error}")))? else { return Ok(None) };
        match Self::checked(output) {
            Err(error) if !has_no_commits(&error) => Err(error),
            _ => Ok(Some(found)),
        }
    }
}

/// Commits, the newest first, in the order of git's `--date-order`: each before its parents, and among those that may come next the
/// one committed last (`VcsLogSorter.sortByDateTopoOrder`).
fn sorted(commits: Vec<Commit>) -> Vec<Commit> {
    let rows: HashMap<&str, usize> = commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
    let parents: Vec<Vec<usize>> =
        commits.iter().map(|commit| commit.parents.iter().filter_map(|parent| rows.get(parent.as_str()).copied()).collect()).collect();
    let mut children = vec![0; commits.len()];
    for &parent in parents.iter().flatten() {
        children[parent] += 1;
    }
    // Of commits made at the same time the one found first comes first.
    let mut found = 0;
    let mut next = BinaryHeap::new();
    let mut add = |next: &mut BinaryHeap<_>, row: usize| {
        next.push((commits[row].commit_time, Reverse(found), row));
        found += 1;
    };
    for row in (0..commits.len()).filter(|&row| children[row] == 0) {
        add(&mut next, row);
    }
    let mut order = Vec::with_capacity(commits.len());
    while let Some((_, _, row)) = next.pop() {
        order.push(row);
        for &parent in &parents[row] {
            children[parent] -= 1;
            if children[parent] == 0 {
                add(&mut next, parent);
            }
        }
    }
    let mut commits: Vec<Option<Commit>> = commits.into_iter().map(Some).collect();
    order.into_iter().filter_map(|row| commits[row].take()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::tests::{git, repository};

    fn commit(folder: &std::path::Path, message: &str, time: i64) -> String {
        let date = format!("{time} +0000");
        let mut command = std::process::Command::new("git");
        command.current_dir(folder).env("GIT_COMMITTER_DATE", &date).env("GIT_AUTHOR_DATE", &date);
        command.args(["commit", "-q", "--allow-empty", "-m", message]);
        assert!(command.output().unwrap().status.success());
        git(folder, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    #[test]
    fn hashes_are_read_and_told() {
        let text = "0123456789abcdef0123456789abcdef01234567";
        let hash = CommitHash::parse(text).unwrap();
        assert_eq!(hash.to_string(), text);
        assert_eq!(hash, CommitHash::parse(&text.to_uppercase()).unwrap());
        assert!(hash.starts_with("01234") && hash.starts_with("012345678") && hash.starts_with("0123456789ABC") && !hash.starts_with("02"));
        assert!(!hash.starts_with(&format!("{text}0")), "longer than it");
        assert_eq!(CommitHash::parse("0123x"), None);
        assert_eq!(CommitHash::parse("abc"), None);
        assert_eq!(CommitHash::parse(""), None);
        assert_eq!(CommitHash::parse(&"ab".repeat(32)).unwrap().to_string(), "ab".repeat(32));
        assert_eq!(CommitHash::parse(&"ab".repeat(33)), None);
    }

    #[test]
    fn reads_the_last_commits_and_all() {
        let (folder, repository) = repository();
        let path = folder.path();
        let start = 1_700_000_000;
        commit(path, "one", start);
        git(path, &["checkout", "-q", "-b", "side"]);
        // Older than its parent, as a wrong clock makes it.
        commit(path, "aside", start - 500);
        git(path, &["checkout", "-q", "-"]);
        for index in 1..=4 {
            commit(path, &format!("main {index}"), start + index);
        }
        git(path, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        git(path, &["checkout", "-q", "--detach"]);
        commit(path, "tagged only", start + 9);
        git(path, &["tag", "far"]);
        git(path, &["checkout", "-q", "-"]);

        let subjects = |commits: &[Commit]| commits.iter().map(|commit| commit.subject.clone()).collect::<Vec<_>>();
        let whole = repository.log_with(&[&LOG_ALL[..], &["--date-order"]].concat()).unwrap();
        let recent = repository.recent_commits(100).unwrap();
        assert!(recent.are_all);
        assert_eq!(recent.commits, whole, "sorted as git sorts them, those of tags too");
        let few = repository.recent_commits(2).unwrap();
        assert!(!few.are_all);
        assert_eq!(few.commits.len(), 2);

        let mut told = Vec::new();
        let is_all = repository
            .read_all_commits(&Progress::default(), |commit| {
                let parents: Vec<String> = commit.parents.iter().map(CommitHash::to_string).collect();
                told.push((commit.hash.to_string(), parents, commit.time, commit.author.to_owned(), commit.author_email.to_owned()));
            })
            .unwrap();
        assert!(is_all);
        let expected: Vec<_> = whole
            .iter()
            .map(|commit| {
                (commit.hash.clone(), commit.parents.clone(), commit.commit_time, commit.author.clone(), commit.author_email.clone())
            })
            .collect();
        assert_eq!(told, expected);

        let hashes: Vec<CommitHash> = [&whole[3], &whole[0]].iter().map(|commit| CommitHash::parse(&commit.hash).unwrap()).collect();
        let mut read = subjects(&repository.commits_with(&hashes).unwrap());
        read.sort();
        let mut asked = subjects(&[whole[3].clone(), whole[0].clone()]);
        asked.sort();
        assert_eq!(read, asked);
        assert_eq!(subjects(&repository.commits_from(&["side".into()], 1).unwrap()), ["aside"]);
    }

    #[test]
    fn nothing_is_read_where_nothing_was_committed() {
        let folder = tempfile::tempdir().unwrap();
        git(folder.path(), &["init", "-q"]);
        let repository = Repository::discover(&folder.path().join("a")).unwrap();
        let recent = repository.recent_commits(10).unwrap();
        assert!(recent.commits.is_empty() && recent.are_all);
        assert!(repository.read_all_commits(&Progress::default(), |_| panic!("no commits")).unwrap());
        assert_eq!(repository.find_commits(&LogQuery::default(), &Progress::default()).unwrap(), Some(Vec::new()));
    }

    #[test]
    fn finds_commits() {
        let (folder, repository) = repository();
        let path = folder.path();
        let start = 1_700_000_000;
        commit(path, "Fix (a|b) in main", start + 1);
        commit(path, "fix a", start + 2);
        std::fs::write(path.join("[x].txt"), "x").unwrap();
        git(path, &["add", "-A"]);
        commit(path, "Add a file\n\nIt has a fix, too", start + 3);
        let by = |name: &str, email: &str, message: &str| {
            git(
                path,
                &["-c", &format!("user.name={name}"), "-c", &format!("user.email={email}"), "commit", "-q", "--allow-empty", "-m", message],
            );
        };
        by("A.B", "ab@example.com", "theirs");
        by("AxB", "ab@example.com", "somebody else's");
        let found = |query: LogQuery| -> Vec<String> {
            let hashes = repository.find_commits(&query, &Progress::default()).unwrap().unwrap();
            hashes.iter().map(|hash| repository.commits_with(&[*hash]).unwrap()[0].subject.clone()).collect()
        };
        let text = |text: &str, is_regex, match_case| {
            let text = Some(QueryText { text: text.to_owned(), is_regex, match_case });
            LogQuery { text, ..Default::default() }
        };
        assert_eq!(found(text("fix", false, false)), ["Add a file", "fix a", "Fix (a|b) in main"]);
        assert_eq!(found(text("Fix", false, true)), ["Fix (a|b) in main"]);
        assert_eq!(found(text("(a|b)", false, false)), ["Fix (a|b) in main"], "not an expression");
        assert_eq!(found(text("^fix (a|b)$", true, false)), ["fix a"]);
        assert_eq!(found(LogQuery { limit: Some(1), ..text("fix", false, false) }), ["Add a file"]);
        assert_eq!(found(LogQuery { paths: vec!["[x].txt".into()], ..Default::default() }), ["Add a file"]);
        let time = |seconds: i64| Some((start + seconds) * 1000);
        let between = LogQuery { after: time(2), before: time(3), ..Default::default() };
        assert_eq!(found(between), ["Add a file", "fix a"]);
        let authors = || vec![("A.B".to_owned(), "ab@example.com".to_owned())];
        assert_eq!(found(LogQuery { authors: authors(), ..Default::default() }), ["theirs"]);
        assert_eq!(found(LogQuery { authors: authors(), ..text("theirs", false, false) }), ["theirs"]);
        assert_eq!(found(LogQuery { starts: vec!["HEAD~4..HEAD~2".into()], ..Default::default() }), ["Add a file", "fix a"]);

        let cancelled = Progress::default();
        cancelled.cancel();
        assert_eq!(repository.find_commits(&LogQuery::default(), &cancelled).unwrap(), None);
    }
}
