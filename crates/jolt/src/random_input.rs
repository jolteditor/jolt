//! Any mouse and keyboard input in the window of a small project: nothing panics. `ITERATIONS=500 cargo test -p jolt random_input` tries
//! more, `SEED` one of them again.

use std::collections::BTreeSet;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Action, App, TestAppContext, TestBackgroundExecutorExt as _, VisualTestContext, px, size};
use jolt_actions::MenuEntry;
use jolt_ui::PerformAction;
use jolt_ui::pipette::PipetteScreen;
use jolt_ui::random_input::{NoScreen, RandomInput};
use jolt_util::machine_path::MachinePath;
use rand::Rng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

/// The folder that the process of a test started by [`run_alone`] has to itself.
const OWN_FOLDER: &str = "JOLT_RANDOM_INPUT_FOLDER";

#[test]
fn does_not_panic() {
    run_alone("random_input::any_input");
}

/// Runs an ignored test in a process of its own, with an empty home folder and no programs but the system's: nothing of the user's
/// is changed, and no language server starts.
pub(crate) fn run_alone(test: &str) {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = dunce::canonicalize(folder.path()).map(|path| (path, folder)).expect("it is there");
    let mut command = Command::new(std::env::current_exe().expect("this program"));
    command.args(["--ignored", "--exact", test, "--nocapture"]).env(OWN_FOLDER, &folder.0).env("SHLVL", "1");
    // Where files go that get a name without a folder.
    command.current_dir(&folder.0);
    for home in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"] {
        command.env(home, &folder.0);
    }
    if cfg!(unix) {
        command.env("PATH", "/usr/bin:/bin");
    }
    let output = command.output().expect("it runs");
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && text.contains("1 passed"), "{text}");
}

/// What the project's repository is in the middle of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Repository {
    /// Two branches, a few commits, a stash, and changes that are staged, unstaged and new.
    Changed,
    /// The same with a remote, which has a commit more and one less.
    Remote,
    Merging,
    Rebasing,
    Detached,
    /// No commit yet.
    New,
    None,
}

const REPOSITORIES: [Repository; 7] = [
    Repository::Changed,
    Repository::Remote,
    Repository::Merging,
    Repository::Rebasing,
    Repository::Detached,
    Repository::New,
    Repository::None,
];

fn make_project(root: &MachinePath, repository: Repository) {
    let run = |args: &[&str]| Command::new("git").current_dir(root.as_local().unwrap()).args(args).output().expect("git runs");
    let git = |args: &[&str]| {
        let output = run(args);
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    };
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder").as_local().unwrap())
            .and_then(|()| std::fs::write(path.as_local().unwrap(), text))
            .expect("it is written");
    };
    std::fs::create_dir_all(root.as_local().unwrap()).expect("a folder");
    if repository != Repository::None {
        git(&["init", "-q", "-b", "main"]);
    }
    write("notes.txt", "one\ntwo\nthree\n\nfour\n");
    write("docs/read me.md", "# Title\n\nSome *text* with a [link](notes.txt).\n\n- a\n- b\n");
    write("docs/deep/er/data.json", "{\n  \"a\": [1, 2, {\"b\": null}],\n  \"long\": \"é 日本 😀\"\n}\n");
    write("src/main.rs", "//! Docs.\n\nfn main() {\n    let a = [1, 2];\n    if a[0] == 1 {\n        println!(\"{a:?}\");\n    }\n}\n");
    write("page.html", "<html>\n<body>\n  <p class=\"a\">text</p>\n</body>\n</html>");
    write("empty.txt", "");
    if repository == Repository::None {
        return;
    }
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
        git(&["config", key, value]);
    }
    if repository == Repository::New {
        return;
    }
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "First"]);
    git(&["checkout", "-q", "-b", "feature/a-branch-with-a-name"]);
    write("notes.txt", "one\n2\nthree\n\nfour\nfive\n");
    git(&["commit", "-q", "-am", "Change the notes\n\nWith a body."]);
    git(&["checkout", "-q", "main"]);
    write("docs/more.txt", "more\n");
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "Add more"]);
    write("notes.txt", "one\nstashed\n");
    git(&["stash", "-q"]);
    write("notes.txt", "one\ntwo\n3\n\nfour\n");
    write("docs/more.txt", "more\nand more\n");
    git(&["add", "docs/more.txt"]);
    write("new file.txt", "new\n");
    // Both change the notes' third line or the one before it.
    const OTHER: &str = "feature/a-branch-with-a-name";
    let conflicts = |args: &[&str]| assert!(!run(args).status.success(), "{args:?} stops at a conflict");
    match repository {
        Repository::Changed | Repository::New | Repository::None => {}
        Repository::Remote => {
            let remote = root.with_file_name("remote.git").to_string_lossy().into_owned();
            git(&["init", "-q", "--bare", "-b", "main", &remote]);
            git(&["remote", "add", "origin", &remote]);
            git(&["stash", "-q"]);
            git(&["commit", "-q", "--allow-empty", "-m", "Theirs"]);
            git(&["push", "-q", "-u", "origin", "main", OTHER]);
            git(&["reset", "-q", "--hard", "HEAD~1"]);
            git(&["commit", "-q", "--allow-empty", "-m", "Ours"]);
            git(&["stash", "pop", "-q"]);
        }
        Repository::Merging => {
            git(&["commit", "-q", "-am", "Change them too"]);
            conflicts(&["merge", "-q", OTHER]);
        }
        Repository::Rebasing => {
            git(&["commit", "-q", "-am", "Change them too"]);
            conflicts(&["rebase", "-q", OTHER]);
        }
        Repository::Detached => git(&["checkout", "-q", "--detach"]),
    }
}

/// Files of the project to open at the start.
const FILES: &[&str] =
    &["notes.txt", "docs/read me.md", "docs/deep/er/data.json", "docs/more.txt", "new file.txt", "src/main.rs", "page.html", "empty.txt"];

/// Those with a shortcut or in the main menu, each once.
fn actions(cx: &App) -> Vec<(String, Box<dyn Action>)> {
    fn add(entries: Vec<MenuEntry>, into: &mut BTreeSet<String>) {
        for entry in entries {
            match entry {
                MenuEntry::Action { id, .. } => {
                    into.insert(id);
                }
                MenuEntry::Submenu { children, .. } => add(children, into),
                MenuEntry::Separator(_) => {}
            }
        }
    }
    let system = &cx.global::<jolt_settings::Keymaps>().active;
    // In an order that is the same for the same seed.
    let mut ids: BTreeSet<_> = system.keymap.action_ids().map(str::to_owned).collect();
    add(system.registry.menu(jolt_actions::MAIN_MENU), &mut ids);
    // It would ask on the internet.
    ids.remove("CheckForUpdate");
    ids.into_iter().map(|id| (id.clone(), Box::new(PerformAction { id: id.into() }) as Box<dyn Action>)).collect()
}

/// A new folder in that of the test's process; none in any other process.
pub(crate) fn own_folder() -> Option<tempfile::TempDir> {
    // A search of projects finds parts of their paths too, so a random name would be found now and then.
    static MADE: AtomicUsize = AtomicUsize::new(1);
    let name = MADE.fetch_add(1, Ordering::Relaxed).to_string();
    let folder = tempfile::Builder::new().prefix(&name).rand_bytes(0).tempdir_in(std::env::var_os(OWN_FOLDER)?);
    Some(folder.expect("a folder"))
}

/// The program without a project, with its settings in `folder`.
pub(crate) fn start(folder: &tempfile::TempDir, theme: &str, cx: &mut TestAppContext) {
    // Git and the watchers of files have threads of their own.
    cx.executor().allow_parking();
    jolt_settings::use_test_folder(folder.path().join("settings"));
    jolt_workbench::use_test_trash(folder.path().with_file_name("trash"));
    cx.update(|cx| {
        jolt_ui::init(theme, cx).expect("the theme");
        jolt_ui::clipboard::keep_private(Some("pasted\n  text".into()), cx);
        cx.set_global(PipetteScreen(Rc::new(NoScreen)));
        jolt_workbench::init(cx);
        jolt_settings::init(cx);
        crate::menus::init(cx);
    });
}

#[gpui::test(iterations = 5)]
#[ignore = "does_not_panic runs it in a process of its own"]
fn any_input(cx: &mut TestAppContext, mut random: StdRng) {
    let Some(folder) = own_folder() else { return };
    let root = folder.path().join("project");
    let repository = *REPOSITORIES.choose(&mut random).expect("one");
    make_project(MachinePath::new(&root), repository);
    start(&folder, ["Islands Dark", "Islands Light"].choose(&mut random).expect("a theme"), cx);
    cx.update(|cx| {
        jolt_settings::trusted_projects::set_trusted(MachinePath::new(&root), true, cx);
        jolt_workbench::open_project(root.clone().into(), jolt_workbench::Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = *cx.windows().first().expect("the project's window");
    VisualTestContext::from_window(window, cx).simulate_resize(size(px(1400.), px(900.)));
    cx.run_until_parked_with_frame();
    let count = random.random_range(0..4);
    let files: Vec<_> = FILES.choose_multiple(&mut random, count).copied().filter(|file| root.join(file).exists()).collect();
    for file in &files {
        window.update(cx, |_, window, cx| jolt_workbench::open_in(window, root.join(file).into(), cx)).expect("it is open");
        cx.run_until_parked_with_frame();
    }
    let mut actions = cx.update(|cx| actions(cx));
    let mut what = format!("main window with {files:?}, repository {repository:?}");
    // Half of the time all the input goes to a dialog or popup that one of the actions opened.
    if random.random_bool(0.5) {
        for _ in 0..60 {
            let (name, action) = actions.choose(&mut random).expect("an action");
            window.update(cx, |_, window, cx| window.dispatch_action(action.boxed_clone(), cx)).expect("it is open");
            cx.run_until_parked_with_frame();
            what += &format!("\nruns {name}");
            if !cx.windows().contains(&window) {
                return;
            }
            if cx.windows().len() > 1 {
                actions.clear();
                break;
            }
        }
    }
    let input =
        RandomInput { what, steps: 60, left: px(0.), places: |_| Vec::new(), widths: 340. ..1900., heights: &[200., 700., 1100.], actions };
    input.run(window, cx, &mut random);
}
