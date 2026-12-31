//! What several modules' tests need.

use std::rc::Rc;

use futures::FutureExt as _;
use gpui::App;
use jolt_git::Repository;
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, MenuEntry, MenuItem};
use jolt_util::machine_path::MachinePath;

/// Has the texts of the bundles.
pub(crate) fn load_texts(cx: &mut App) {
    let bundles = jolt_actions::ActionSystem::load_bundled("Mac OS X 10.5+").bundles;
    cx.set_global(ActionTexts {
        text: Rc::new(|_, _| None),
        description: Rc::new(|_| None),
        message: Rc::new(move |bundle, key| bundles.get(bundle, key).map(|text| text.to_owned().into())),
    });
}

/// Has the entries of the action groups, without those that are groups themselves.
pub(crate) fn load_groups(cx: &mut App) {
    let registry = jolt_actions::ActionSystem::load_bundled("Mac OS X 10.5+").registry;
    let entries = move |group: &str, place: Option<&str>| {
        let entry = |entry| match entry {
            jolt_actions::MenuEntry::Action { id, text } => {
                Some(MenuEntry::Item(MenuItem { enabled: false, unported: true, ..MenuItem::new(id, text) }))
            }
            jolt_actions::MenuEntry::Separator(_) => Some(MenuEntry::Separator),
            jolt_actions::MenuEntry::Submenu { .. } => None,
        };
        registry.menu_at(group, place).into_iter().filter_map(entry).collect()
    };
    cx.set_global(ActionGroups(Rc::new(entries)));
}

/// A hash that ends in this number.
pub(crate) fn hash(number: usize) -> String {
    format!("{number:040x}")
}

/// Runs git in a folder and gives what it printed.
pub(crate) fn git(folder: &MachinePath, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    // Its own work in the background would change the files of a repository while a test copies it.
    command.current_dir(folder.as_local().unwrap()).args(["-c", "maintenance.auto=false"]).args(args);
    let output = command.output().expect("git runs");
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
}

/// A repository on `main` with these files in its first commit.
pub(crate) fn repository(files: &[(&str, &str)]) -> (tempfile::TempDir, Repository) {
    let folder = tempfile::tempdir().expect("a folder");
    git(MachinePath::new(folder.path()), &["init", "-q", "-b", "main"]);
    let settings = [
        "user.name=T",
        "user.email=t@example.org",
        "commit.gpgsign=false",
        "tag.gpgsign=false",
        "core.autocrlf=false",
        "core.hooksPath=none",
    ];
    for (key, value) in settings.iter().filter_map(|setting| setting.split_once('=')) {
        git(MachinePath::new(folder.path()), &["config", key, value]);
    }
    commit(MachinePath::new(folder.path()), files, "first");
    let repository = Repository::locate(folder.path()).expect("the repository");
    (folder, repository)
}

/// Starts the worker, which the app does before anything asks it. What it is asked for first would take longer otherwise.
pub(crate) fn connect(cx: &mut gpui::TestAppContext) {
    cx.update(crate::workers::start);
    cx.run_until_parked();
}

/// The repository as the app has it: a worker does what it is asked for.
pub(crate) fn on_worker(repository: &Repository, cx: &mut gpui::TestAppContext) -> crate::git::Repository {
    connect(cx);
    cx.update(|cx| crate::git::Repository::in_folder(MachinePath::new(repository.root()), cx))
}

/// Has the worker told what is in these folders of the project at `root`. It is known for as long as the test has the result.
pub(crate) fn know(
    root: &MachinePath,
    folders: &[&str],
    cx: &mut gpui::TestAppContext,
) -> gpui::Entity<crate::project_files::ProjectFiles> {
    connect(cx);
    let files = cx.update(|cx| crate::project_files::ProjectFiles::of(root, cx));
    let folders = folders.iter().map(|folder| root.join(folder)).collect();
    let later = files.update(cx, |files, cx| files.known(folders, cx));
    cx.run_until_parked();
    assert!(later.err().is_none_or(|later| later.now_or_never().is_some()));
    files
}

/// What a future gives, in a test that doesn't wait itself.
pub(crate) fn wait<T>(future: impl Future<Output = T>, cx: &gpui::TestAppContext) -> T {
    cx.foreground_executor().block_on(future)
}

/// What something was told that the app does on its own.
pub(crate) fn told<T>(mut told: futures::channel::oneshot::Receiver<T>, cx: &mut gpui::TestAppContext) -> T {
    cx.run_until_parked();
    told.try_recv().expect("it was not dropped").expect("it is done")
}

/// Commits the files with all else that has changed.
pub(crate) fn commit(folder: &MachinePath, files: &[(&str, &str)], message: &str) {
    for (name, text) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder").as_local().unwrap()).expect("made");
        std::fs::write(path.as_local().unwrap(), text).expect("written");
    }
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", message]);
}

/// A project whose `main` tracks `origin/work`, where someone else has pushed two commits, the second of which isn't fetched.
/// `main` has one of its own.
pub(crate) fn diverged_project() -> (tempfile::TempDir, tempfile::TempDir, Repository) {
    let (folder, repository) = repository(&[("a.txt", "a")]);
    let root = repository.root();
    jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(root));
    let others = tempfile::tempdir().expect("a folder");
    git(MachinePath::new(others.path()), &["init", "-q", "--bare", "remote"]);
    let remote = others.path().join("remote").to_string_lossy().into_owned();
    git(MachinePath::new(root), &["remote", "add", "origin", &remote]);
    git(MachinePath::new(root), &["push", "-q", "-u", "origin", "main:work"]);
    git(MachinePath::new(others.path()), &["clone", "-q", "-b", "work", &remote, "clone"]);
    let clone = others.path().join("clone");
    for setting in ["user.name=O", "user.email=o@example.org", "commit.gpgsign=false"] {
        let (key, value) = setting.split_once('=').expect("a value");
        git(MachinePath::new(&clone), &["config", key, value]);
    }
    commit(MachinePath::new(&clone), &[("b.txt", "b")], "theirs");
    git(MachinePath::new(&clone), &["push", "-q", "origin", "work"]);
    git(MachinePath::new(root), &["fetch", "-q", "origin"]);
    commit(MachinePath::new(&clone), &[("b.txt", "bb")], "theirs, later");
    git(MachinePath::new(&clone), &["push", "-q", "origin", "work"]);
    commit(MachinePath::new(root), &[("a.txt", "ours")], "ours");
    (folder, others, repository)
}

pub(crate) fn is_there(path: &MachinePath) -> bool {
    path.as_local().is_some_and(std::path::Path::exists)
}

pub(crate) fn is_folder(path: &MachinePath) -> bool {
    path.as_local().is_some_and(std::path::Path::is_dir)
}
