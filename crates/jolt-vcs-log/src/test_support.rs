//! What several modules' tests need.

use std::path::Path;

use jolt_git::Repository;

/// A hash that ends in this number.
pub fn hash(number: usize) -> String {
    format!("{number:040x}")
}

/// Runs git in a folder and gives what it printed.
pub fn git(folder: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").current_dir(folder).args(args).output().expect("git runs");
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
}

/// A repository on `main` with these files in its first commit.
pub fn repository(files: &[(&str, &str)]) -> (tempfile::TempDir, Repository) {
    let folder = tempfile::tempdir().expect("a folder");
    git(folder.path(), &["init", "-q", "-b", "main"]);
    let settings = [
        "user.name=T",
        "user.email=t@example.org",
        "commit.gpgsign=false",
        "tag.gpgsign=false",
        "core.autocrlf=false",
        "core.hooksPath=none",
    ];
    for (key, value) in settings.iter().filter_map(|setting| setting.split_once('=')) {
        git(folder.path(), &["config", key, value]);
    }
    commit(folder.path(), files, "first");
    let repository = Repository::locate(folder.path()).expect("the repository");
    (folder, repository)
}

/// Commits the files with all else that has changed.
pub fn commit(folder: &Path, files: &[(&str, &str)], message: &str) {
    for (name, text) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        std::fs::write(path, text).expect("written");
    }
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", message]);
}
