// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/commands/GitImpl.java (clone)
// - plugins/git4idea/backend/src/commands/GitStandardProgressAnalyzer.java
// - plugins/git4idea/backend/src/checkout/GitCheckoutProvider.java
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/CloneDvcsValidationUtils.java
// - platform/dvcs-impl/src/com/intellij/dvcs/repo/ClonePathProvider.java

//! Cloning a repository, what can be cloned, and how far it is.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::{Error, Progress, Result, git_in};

/// Clones the repository at `url` into `folder`, which there isn't yet or which is empty. None once cancelled.
pub fn clone(url: &str, folder: &Path, progress: &Progress) -> Option<Result<()>> {
    let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
        return Some(Err(Error(format!("{} is no folder to clone into", folder.display()))));
    };
    if let Err(error) = std::fs::create_dir_all(parent) {
        return Some(Err(Error(format!("Cannot create {}: {error}", parent.display()))));
    }
    let was_there = folder.exists();
    let mut command = git_in(parent);
    if cfg!(windows) {
        command.args(["-c", "core.longpaths=true"]);
    }
    // `git.clone.recurse.submodules`, which is on.
    command.args(["clone", "--progress", "--recurse-submodules", "--", url]).arg(name);
    let output = match progress.output(&mut command) {
        Ok(Some(output)) => output,
        Ok(None) => {
            // Git takes away what it made when it is asked to stop. Windows has no asking.
            if cfg!(windows) && !was_there && folder.join(".git").exists() {
                std::fs::remove_dir_all(folder).ok();
            }
            return None;
        }
        Err(error) => return Some(Err(Error(format!("Cannot run git: {error}")))),
    };
    if output.status.success() {
        return Some(Ok(()));
    }
    let said = Error(String::from_utf8_lossy(&output.stderr).into_owned());
    let lines: Vec<_> = said.presentable_lines().into_iter().filter(|line| is_error(line)).collect();
    let text = if lines.is_empty() { format!("Failed to clone repository {url}") } else { lines.join("\n") };
    Some(Err(Error(text)))
}

/// `NON_ERROR_LINE_PREFIXES`.
fn is_error(line: &str) -> bool {
    let line = line.trim().to_lowercase();
    !line.is_empty() && !["cloning into", "remote:", "submodule"].iter().any(|prefix| line.starts_with(prefix))
}

/// `sanitizeCloneUrl`: the address in what was typed or pasted, which may be the whole command.
pub fn clone_url(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix("git clone ").unwrap_or(text).trim()
}

/// `checkRepositoryURL`: whether git may find a repository at `url`, by its look, or in a folder of this computer. One with a
/// scheme needs a path as well, where IntelliJ takes the server alone.
pub fn is_clone_url(url: &str) -> bool {
    static WITH_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?i:file:///?|[a-z][a-z0-9+.-]*://[^/\s]+/)[^/\s]\S*$").expect("a pattern"));
    // `SSH_URL_PATTERN`: `[user@]host:path`.
    static SSH: LazyLock<Regex> = LazyLock::new(|| {
        let (name, part) = ("[!-~&&[^@:/]]", "[!-~&&[^/]]");
        Regex::new(&format!(r"^(?:{name}+@)?{name}+(?:\.{name}+)*:/?{part}+(?:/{part}+)*/?$")).expect("a pattern")
    });
    // Git would take it for an option.
    if url.is_empty() || url.starts_with('-') {
        return false;
    }
    if url.contains("://") { WITH_SCHEME.is_match(url) } else { Path::new(url).is_dir() || SSH.is_match(url) }
}

/// `relativeDirectoryPathForVcsUrl`: the name that the clone's folder gets from its address, none if that has no name.
pub fn clone_name(url: &str) -> Option<String> {
    let is_end = |c: char| c == '/' || cfg!(windows) && c == '\\';
    let url = url.trim_end_matches(is_end);
    // The repository's own folder in a working tree.
    let url = url.strip_suffix(".git").map_or(url, |rest| rest.trim_end_matches(is_end));
    let name = url.rsplit(|c: char| is_end(c) || c == ':').next()?;
    let decoded = decoded(name).filter(|name| !name.contains(['/', '\\', '\0']));
    let name = decoded.unwrap_or_else(|| name.to_owned());
    (!matches!(name.trim(), "" | "." | "..")).then_some(name)
}

/// `URLUtil.decode`: `%20` as what it stands for; none if it stands for no text.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| byte == b'%').and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(code) => {
                bytes.push(code);
                rest = &after[2..];
            }
            None => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// How much of a clone is done, of 1, by a line that git reports; none if the line doesn't tell. The shares are those of
/// `GitStandardProgressAnalyzer`, which the files' part comes after: IntelliJ says that all is done while git writes them.
pub fn clone_fraction(line: &str) -> Option<f64> {
    const FILES: f64 = 0.1;
    static OPERATIONS: LazyLock<[(Regex, f64); 5]> = LazyLock::new(|| {
        let operation = |names: &str, share: f64| (Regex::new(&format!(r"(?i)(?:{names}): +(\d+)(%?)")).expect("a pattern"), share);
        [
            operation("Counting objects", 0.05 * (1. - FILES)),
            operation("Compressing objects", 0.1 * (1. - FILES)),
            operation("Receiving objects", 0.8 * (1. - FILES)),
            operation("Resolving deltas", 0.05 * (1. - FILES)),
            operation("Updating files|Checking out files|Filtering content", FILES),
        ]
    });
    let mut before = 0.;
    for (operation, share) in OPERATIONS.iter() {
        if let Some(found) = operation.captures(line) {
            // An older git's count has no share: 5000 objects are taken for all.
            let all = if found[2].is_empty() { 5000. } else { 100. };
            let done = found[1].parse::<f64>().ok()? / all;
            return Some((before + share * done.min(1.)).min(1.));
        }
        before += share;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_address_from_the_command() {
        assert_eq!(clone_url("  git clone https://a.org/b.git "), "https://a.org/b.git");
        assert_eq!(clone_url("git@a.org:b.git\n"), "git@a.org:b.git");
    }

    #[test]
    fn knows_an_address() {
        for url in [
            "https://github.com/jolteditor/jolt",
            "https://github.com/jolteditor/jolt.git",
            "ssh://git@a.org:22/b",
            "git@github.com:jolteditor/jolt.git",
            "host:b",
            "file:///srv/b",
        ] {
            assert!(is_clone_url(url), "{url}");
        }
        for url in ["", "https:", "https://", "https://github.com", "https://github.com/", "jolt", "--upload-pack=x", "https://a.org/b c"] {
            assert!(!is_clone_url(url), "{url}");
        }
        let folder = tempfile::tempdir().unwrap();
        assert!(is_clone_url(&folder.path().display().to_string()));
    }

    #[test]
    fn names_the_folder_after_the_repository() {
        for (url, name) in [
            ("https://github.com/jolteditor/jolt", "jolt"),
            ("https://github.com/jolteditor/jolt.git/", "jolt"),
            ("git@github.com:jolt.git", "jolt"),
            ("https://a.org/my%20notes.git", "my notes"),
            ("https://a.org/a%2Fb", "a%2Fb"),
            ("https://a.org/100%", "100%"),
            ("/home/me/jolt/.git", "jolt"),
        ] {
            assert_eq!(clone_name(url).as_deref(), Some(name), "{url}");
        }
        for url in ["", "https://a.org/..", "/"] {
            assert_eq!(clone_name(url), None, "{url}");
        }
    }

    #[test]
    fn tells_how_far_it_is() {
        let percent = |line: &str| clone_fraction(line).map(|done| (done * 100.).round());
        assert_eq!(percent("Cloning into 'jolt'..."), None);
        assert_eq!(percent("remote: Counting objects: 100% (12/12), done."), Some(5.));
        assert_eq!(percent("remote: Counting objects: 2500"), Some(2.));
        assert_eq!(percent("Receiving objects:  50% (6/12), 1.20 MiB | 2.40 MiB/s"), Some(50.));
        assert_eq!(percent("Resolving deltas: 100% (3/3), done."), Some(90.));
        assert_eq!(percent("Updating files:  50% (10/20)"), Some(95.));
    }

    #[test]
    fn clones() {
        let folder = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| assert!(git_in(folder.path()).args(args).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q", "-b", "main", "from"]);
        let identity = ["-c", "user.name=A", "-c", "user.email=a@a", "-c", "commit.gpgsign=false"];
        git(&[&["-C", "from"], &identity[..], &["commit", "-q", "--allow-empty", "-m", "one"]].concat());
        let from = folder.path().join("from").display().to_string();
        // The folders above it are made.
        let to = folder.path().join("a/b/to");
        assert_eq!(clone(&from, &to, &Progress::default()), Some(Ok(())));
        assert!(to.join(".git").is_dir());
        // What is there stays, and git says why.
        std::fs::write(to.join("file"), "").unwrap();
        let error = clone(&from, &to, &Progress::default()).unwrap().unwrap_err();
        assert!(error.0.starts_with("destination path") && !error.0.contains("Cloning into"), "{error}");
        assert!(to.join("file").exists());
        let nothing = folder.path().join("nothing").display().to_string();
        let error = clone(&nothing, &folder.path().join("c"), &Progress::default()).unwrap().unwrap_err();
        // "repository '…/nothing' does not exist", or on Windows "'…\nothing' does not appear to be a git repository".
        assert!(error.0.contains("nothing' does not "), "{error}");
        assert!(!folder.path().join("c").exists());
        let cancelled = Progress::default();
        cancelled.cancel();
        assert_eq!(clone(&from, &folder.path().join("d"), &cancelled), None);
        assert!(!folder.path().join("d").exists());
    }
}
