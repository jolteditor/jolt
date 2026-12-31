//! Several projects in one window.

use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
use jolt_settings::trusted_projects::{self, TrustedState};
use jolt_ui::PerformAction;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_workbench::{LastOpen, OpenProjects, Showing, SidebarState};

use crate::random_input::{own_folder, run_alone, start};

/// How far down the middle of a line of the open list is, the first project's being 0: a tree's lines, under the toolbar, the search
/// field, the computer's name and the scratch files.
fn line_at(row: f32) -> f32 {
    LIST_TOP + 24. * (row + 2.5)
}

/// The lines over the projects.
const PLACE: f32 = -2.;
const SCRATCH: f32 = -1.;

const LIST_TOP: f32 = 84.;

/// The middle of the arrow of a line in no other one.
const ARROW: f32 = 6. + 12. + 16. + 8.;

#[test]
fn go_on_in_one_window() {
    run_alone("several_projects::one_window");
}

/// The names of the open projects, the one in front in capitals, and those that are waiting in brackets.
fn open(cx: &TestAppContext) -> Vec<String> {
    let name = |project: &jolt_workbench::OpenProject| match project.in_front {
        true => project.name.to_uppercase(),
        false if project.is_waiting => format!("({})", project.name),
        false => project.name.to_string(),
    };
    cx.read(|cx| cx.global::<OpenProjects>().0.iter().map(name).collect())
}

fn perform(id: &'static str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    window.update(cx, |_, window, cx| window.dispatch_action(Box::new(PerformAction { id: id.into() }), cx)).expect("it is open");
    cx.run_until_parked_with_frame();
}

/// What this computer's home says, without the columns beside the names. Nothing while a project is in front.
fn home(cx: &TestAppContext) -> Vec<String> {
    let rows = cx.read(jolt_workbench::describe_empty);
    rows.iter().map(|row| row.split('\t').next().unwrap_or_default().to_owned()).collect()
}

/// The list of projects, without the line of the scratch files.
fn sidebar(cx: &TestAppContext) -> Vec<String> {
    let mut lines = cx.read(jolt_workbench::describe_sidebar);
    lines.retain(|line| line != "  Scratch");
    lines
}

fn unsaved(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<MachinePathBuf> {
    window.update(cx, |_, window, cx| jolt_workbench::unsaved_files(window, cx)).expect("it is open").expect("it shows a project")
}

#[gpui::test]
#[ignore = "go_on_in_one_window runs it in a process of its own"]
fn one_window(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["a", "b", "c"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        std::fs::write(root.join("text.txt"), "text\n").expect("a file");
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), true, cx));
    }
    // All at once: the first one's window is not there yet when the others are asked for.
    let showings = [Showing::InFront, Showing::InFront, Showing::Behind];
    cx.update(|cx| {
        for (root, showing) in roots.iter().zip(showings) {
            jolt_workbench::open_project(root.clone().into(), showing, |_, _, _| {}, cx);
        }
    });
    cx.run_until_parked_with_frame();
    assert_eq!((cx.windows().len(), open(cx)), (1, vec!["a".into(), "B".into(), "c".into()]));

    // The list of them beside the one in front has icons only at first, and a hint says how the names show. Whoever has shown
    // them has seen it.
    let hint_seen = || jolt_settings::AppProperties::get("got.it.tooltip.projects.sidebar.names").is_some();
    assert_eq!((cx.read(jolt_workbench::sidebar_state), hint_seen()), (Some(SidebarState::Folded), false));
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx));
    cx.run_until_parked_with_frame();
    assert!(hint_seen());
    let window = cx.windows()[0];
    let list = |cx: &mut TestAppContext| sidebar(cx);
    assert_eq!(list(cx)[1..], ["  a", "* b", "  c"]);
    let click = |row: f32, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(100.), gpui::px(line_at(row)));
        VisualTestContext::from_window(window, cx).simulate_click(place, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
    };
    click(2., cx);
    assert_eq!(open(cx), ["a", "b", "C"]);
    // Hidden, there is nothing to click there. Each way to show it can be drawn.
    for state in [SidebarState::Folded, SidebarState::Hidden] {
        cx.update(|cx| jolt_workbench::set_sidebar_state(Some(state), cx));
        cx.run_until_parked_with_frame();
    }
    click(0., cx);
    assert_eq!(open(cx), ["a", "b", "C"]);
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx));
    cx.run_until_parked_with_frame();
    click(1., cx);
    assert_eq!(open(cx), ["a", "B", "c"]);

    // Its edge can be dragged, as far as there is room for the list's buttons and for the project.
    let edge = |x: f32| gpui::point(gpui::px(x), gpui::px(400.));
    let least = gpui::px(200.);
    let half = window.update(cx, |_, window, _| window.viewport_size().width / 2.).expect("it is open");
    for (from, to, width) in [(278., 320., gpui::px(320.)), (320., 20., least), (200., 5000., half)] {
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(edge(from), gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(edge(to), gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(edge(to), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked_with_frame();
        assert_eq!(cx.read(jolt_workbench::sidebar_width), width);
    }

    // The focus is where it was in each.
    let text = |root: &MachinePath| std::fs::read_to_string(root.join("text.txt").as_local().unwrap()).expect("the file");
    window.update(cx, |_, window, cx| jolt_workbench::open_in(window, roots[1].join("text.txt").into(), cx)).expect("it is open");
    cx.run_until_parked_with_frame();
    let type_text = |text: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_input(text);
        cx.run_until_parked_with_frame();
    };
    type_text("1", cx);
    assert_eq!(unsaved(window, cx), [roots[1].join("text.txt")]);
    perform("NextProjectWindow", window, cx);
    assert_eq!((open(cx), unsaved(window, cx)), (vec!["a".into(), "b".into(), "C".into()], Vec::new()));
    assert_eq!(cx.read(jolt_workbench::all_unsaved_files), [roots[1].join("text.txt")]);
    type_text("nowhere", cx);
    perform("NextProjectWindow", window, cx);
    assert_eq!(open(cx), ["A", "b", "c"]);
    window.update(cx, |_, window, cx| jolt_workbench::open_in(window, roots[0].join("text.txt").into(), cx)).expect("it is open");
    cx.run_until_parked_with_frame();
    type_text("0", cx);
    perform("NextProjectWindow", window, cx);
    type_text("2", cx);
    perform("PreviousProjectWindow", window, cx);
    type_text("3", cx);
    // Of all projects, in front or not.
    assert!(save_all(cx));
    assert_eq!([&roots[0], &roots[1], &roots[2]].map(|root| text(MachinePath::new(root))), ["03text\n", "12text\n", "text\n"]);

    // A project that is open comes to the front.
    cx.update(|cx| jolt_workbench::open_or_activate(roots[1].clone().into(), cx));
    cx.run_until_parked_with_frame();
    assert_eq!((cx.windows().len(), open(cx)), (1, vec!["a".into(), "B".into(), "c".into()]));
    // Closing one saves its files, lets go of all it had, and shows the next one, or the one before the last.
    type_text("4", cx);
    perform("CloseProject", window, cx);
    assert_eq!((open(cx), text(MachinePath::new(&roots[1]))), (vec!["a".into(), "C".into()], "124text\n".into()));
    assert_eq!(list(cx)[1..], ["  a", "* c", "  b (closed)"]);
    perform("CloseProject", window, cx);
    assert_eq!(open(cx), ["A"]);
    type_text("5", cx);
    perform("CloseProject", window, cx);
    // Without any the window stays, with this computer's home, and the next start knows that all were closed.
    assert_eq!((cx.windows().len(), open(cx), text(MachinePath::new(&roots[0]))), (1, Vec::new(), "035text\n".into()));
    let mut left = list(cx)[1..].to_vec();
    left.sort();
    assert_eq!(left, ["  a (closed)", "  b (closed)", "  c (closed)"]);
    assert_eq!(jolt_workbench::last_open(), Some(LastOpen::default()));
    let shown = home(cx);
    assert_eq!((shown[0].as_str(), shown.len()), ("home", 4));
    // What acts on a project does nothing then.
    for id in ["CloseProject", "FindInPath", "SaveAll", "NextProjectWindow", "ActivateProjectToolWindow"] {
        perform(id, window, cx);
    }
    for state in [SidebarState::Folded, SidebarState::Hidden, SidebarState::Open] {
        cx.update(|cx| jolt_workbench::set_sidebar_state(Some(state), cx));
        cx.run_until_parked_with_frame();
    }
    // The arrow keys and Enter open one of them.
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    press("down down up down", cx);
    let chosen = home(cx)[2].strip_prefix("* ").expect("the second one is selected").replace(" (closed)", "");
    press("enter", cx);
    assert_eq!((cx.windows().len(), open(cx)), (1, vec![chosen.to_uppercase()]));
    assert!(home(cx).is_empty());
    let chosen = folder.path().join(&chosen);
    assert_eq!(jolt_workbench::last_open(), Some(LastOpen { folders: vec![chosen.clone().into()], front: Some(chosen.into()) }));
}

#[test]
fn clone_a_repository() {
    run_alone("several_projects::cloning");
}

#[gpui::test]
#[ignore = "clone_a_repository runs it in a process of its own"]
fn cloning(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = folder.path();
    let git = |args: &[&str]| git(MachinePath::new(folder), args);
    git(&["init", "-q", "-b", "main", "from/lamp"]);
    std::fs::write(folder.join("from/lamp/text.txt"), "text\n").expect("a file");
    git(&["-C", "from/lamp", "add", "."]);
    git(&["-C", "from/lamp", "commit", "-q", "-m", "one"]);
    let other = folder.join("to/other");
    std::fs::create_dir_all(&other).expect("a folder");
    for (root, trusted) in [(&other, true), (&folder.join("to/lamp"), true)] {
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), trusted, cx));
    }
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(other.clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let shown = |cx: &mut TestAppContext| cx.read(jolt_workbench::describe_empty).first().cloned().unwrap_or_default();
    let list = |cx: &mut TestAppContext| sidebar(cx)[1..].to_vec();
    // The address goes into the dialog, and the folder is beside the project used last.
    let clone = |url: &MachinePath, cx: &mut TestAppContext| {
        perform("Git.Clone", window, cx);
        let dialog = *cx.windows().iter().find(|other| **other != window).expect("the dialog");
        let mut cx = VisualTestContext::from_window(dialog, cx);
        cx.simulate_input(&url.display().to_string());
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked_with_frame();
    };
    let lamp = folder.join("from/lamp");
    clone(MachinePath::new(&lamp), cx);
    assert_eq!((cx.windows().len(), open(cx)), (1, vec!["other".into(), "LAMP".into()]));
    // Git for Windows writes its line endings.
    assert_eq!(std::fs::read_to_string(folder.join("to/lamp/text.txt")).expect("the file").trim_end(), "text");
    assert_eq!(shown(cx), "");

    // One that fails says why, while the other projects can be used.
    let broken = folder.join("from/broken");
    std::fs::create_dir(&broken).expect("a folder");
    clone(MachinePath::new(&broken), cx);
    assert!(shown(cx).starts_with("clone broken Failed\t"), "{}", shown(cx));
    assert_eq!(
        (open(cx), list(cx)),
        (vec!["other".into(), "lamp".into()], ["  other", "  lamp main", "* broken\tFailed"].map(String::from).into())
    );
    cx.update(|cx| jolt_workbench::open_or_activate(other.clone().into(), cx));
    cx.run_until_parked_with_frame();
    assert_eq!((shown(cx).as_str(), list(cx)), ("", ["* other", "  lamp main", "  broken\tFailed"].map(String::from).into()));
    // The field over the list finds it, and Enter shows it.
    let mut keys = VisualTestContext::from_window(window, cx);
    keys.simulate_click(gpui::point(gpui::px(100.), gpui::px(62.)), Default::default());
    keys.simulate_input("bro");
    cx.run_until_parked_with_frame();
    assert_eq!(list(cx), ["  broken\tFailed <"]);
    VisualTestContext::from_window(window, cx).simulate_keystrokes("enter");
    cx.run_until_parked_with_frame();
    assert!(shown(cx).starts_with("clone broken Failed\t"));
    cx.update(|cx| jolt_workbench::open_or_activate(other.clone().into(), cx));
    cx.run_until_parked_with_frame();
    assert_eq!((shown(cx).as_str(), list(cx)), ("", ["* other", "  lamp main", "  broken\tFailed"].map(String::from).into()));
    let line = gpui::point(gpui::px(100.), gpui::px(line_at(2.)));
    let click = |button: gpui::MouseButton, cx: &mut TestAppContext| {
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(line, button, Default::default());
        cx.simulate_mouse_up(line, button, Default::default());
        cx.run_until_parked_with_frame();
    };
    click(gpui::MouseButton::Left, cx);
    assert!(shown(cx).starts_with("clone broken Failed\t"));
    // Enter tries again: it is one by now.
    git(&["init", "-q", "-b", "main", "from/broken"]);
    cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(&folder.join("to/broken")), true, cx));
    VisualTestContext::from_window(window, cx).simulate_keystrokes("enter");
    cx.run_until_parked_with_frame();
    assert_eq!(
        (open(cx), list(cx)),
        (vec!["other".into(), "lamp".into(), "BROKEN".into()], ["  other", "  lamp main", "* broken main"].map(String::from).into())
    );

    // Taking one off the list shows the project before it again.
    perform("CloseProject", window, cx);
    assert_eq!(open(cx), ["other", "LAMP"]);
    clone(MachinePath::new(&folder.join("from")), cx);
    assert_eq!(list(cx), ["  other", "  lamp main", "* from\tFailed", "  broken main (closed)"]);
    click(gpui::MouseButton::Middle, cx);
    assert_eq!(
        (open(cx), list(cx)),
        (vec!["other".into(), "LAMP".into()], ["  other", "* lamp main", "  broken main (closed)"].map(String::from).into())
    );
}

#[test]
fn are_asked_about_in_the_window() {
    run_alone("several_projects::trust");
}

#[gpui::test]
#[ignore = "are_asked_about_in_the_window runs it in a process of its own"]
fn trust(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["a", "b", "c"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
    }
    let show = |root: &MachinePath, cx: &mut TestAppContext| {
        cx.update(|cx| jolt_workbench::open_project(root.to_owned(), Showing::InFront, |_, _, _| {}, cx));
        cx.run_until_parked_with_frame();
        // The question comes once the user looks at the window, and waits until "Safe Mode" is painted.
        cx.windows()[0].update(cx, |_, window, _| window.activate_window()).expect("it is open");
        for _ in 0..4 {
            cx.run_until_parked_with_frame();
        }
    };
    let answer = |keys: &str, cx: &mut TestAppContext| {
        let question = *cx.windows().last().expect("the question");
        VisualTestContext::from_window(question, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let states = || roots.each_ref().map(|root| trusted_projects::state(MachinePath::new(root)));
    // A project is there at once, in safe mode, and the question comes over it.
    show(MachinePath::new(&roots[0]), cx);
    let window = cx.windows()[0];
    assert_eq!((cx.windows().len(), open(cx), states()[0]), (2, vec!["A".into()], TrustedState::Unsure));
    // Closing it is no answer, and it comes by itself only once.
    answer("escape", cx);
    assert_eq!((cx.windows(), states()[0]), (vec![window], TrustedState::Unsure));
    show(MachinePath::new(&roots[1]), cx);
    assert_eq!((cx.windows().len(), open(cx)), (2, vec!["a".into(), "B".into()]));
    // What is typed as it comes can't trust the project.
    answer("enter", cx);
    assert_eq!((cx.windows(), states()[1]), (vec![window], TrustedState::No));
    show(MachinePath::new(&roots[0]), cx);
    assert_eq!((cx.windows(), open(cx)), (vec![window], vec!["A".into(), "b".into()]));
    // The user can ask for it, and another project coming to the front closes it.
    perform("ShowTrustProjectDialog", window, cx);
    assert_eq!(cx.windows().len(), 2);
    show(MachinePath::new(&roots[1]), cx);
    assert_eq!((cx.windows(), states()), (vec![window], [TrustedState::Unsure, TrustedState::No, TrustedState::Unsure]));
    perform("ShowTrustProjectDialog", window, cx);
    answer("enter", cx);
    assert_eq!((cx.windows(), states()[1]), (vec![window], TrustedState::Yes));
    // With the box ticked it trusts the projects beside it too, but for those with an answer.
    show(MachinePath::new(&roots[2]), cx);
    answer("shift-tab shift-tab space tab enter", cx);
    assert_eq!((cx.windows(), states()), (vec![window], [TrustedState::Yes; 3]));
}

#[test]
fn ask_about_each_worktree() {
    run_alone("several_projects::trust_of_worktrees");
}

/// Runs git in `folder`.
fn git(folder: &MachinePath, args: &[&str]) {
    let identity = ["-c", "user.name=A", "-c", "user.email=a@a", "-c", "commit.gpgsign=false"];
    let output =
        std::process::Command::new("git").current_dir(folder.as_local().unwrap()).args(identity).args(args).output().expect("git runs");
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

#[gpui::test]
#[ignore = "ask_about_each_worktree runs it in a process of its own"]
fn trust_of_worktrees(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = dunce::canonicalize(folder.path()).expect("its path");
    git(MachinePath::new(&folder), &["init", "-q", "-b", "main", "app"]);
    let app = folder.join("app");
    git(MachinePath::new(&app), &["commit", "-q", "--allow-empty", "-m", "One"]);
    for (path, branch) in [(".claude/worktrees/one", "one"), ("../two", "two"), ("../three", "three")] {
        git(MachinePath::new(&app), &["worktree", "add", "-q", path, "-b", branch]);
    }
    cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(&app), true, cx));
    let show = |root: &MachinePath, cx: &mut TestAppContext| {
        cx.update(|cx| jolt_workbench::open_project(root.to_owned(), Showing::InFront, |_, _, _| {}, cx));
        cx.run_until_parked_with_frame();
        cx.windows()[0].update(cx, |_, window, _| window.activate_window()).expect("it is open");
        for _ in 0..4 {
            cx.run_until_parked_with_frame();
        }
        cx.windows().len()
    };
    let answer = |keys: &str, cx: &mut TestAppContext| {
        let question = *cx.windows().last().expect("the question");
        VisualTestContext::from_window(question, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let roots = [folder.join("app/.claude/worktrees/one"), folder.join("two"), folder.join("three")];
    let states = || roots.each_ref().map(|root| trusted_projects::state(MachinePath::new(root)));
    use TrustedState::{No, Unsure, Yes};
    // One in the project's folder isn't trusted with the project.
    assert_eq!((show(MachinePath::new(&app), cx), show(MachinePath::new(&roots[0]), cx), states()), (1, 2, [Unsure; 3]));
    answer("enter", cx);
    assert_eq!(states(), [No, Unsure, Unsure]);
    // With the box ticked all are, new ones too, but for those with an answer.
    assert_eq!(show(MachinePath::new(&roots[1]), cx), 2);
    answer("shift-tab shift-tab space tab enter", cx);
    assert_eq!((show(MachinePath::new(&roots[2]), cx), states()), (1, [No, Yes, Yes]));
    // That can be taken back, also for one that has been open.
    let shared = app.join(".git");
    cx.update(|cx| trusted_projects::set_worktrees_trusted(MachinePath::new(&shared), false, cx));
    cx.run_until_parked_with_frame();
    assert_eq!(states(), [No, Yes, Unsure]);
}

#[test]
fn go_on_after_a_restart() {
    run_alone("several_projects::restart");
}

#[gpui::test]
#[ignore = "go_on_after_a_restart runs it in a process of its own"]
fn restart(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = folder.path();
    let roots = ["a", "b", "c", "d"].map(|name| folder.join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        std::fs::write(root.join("text.txt"), "text\n").expect("a file");
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), true, cx));
    }
    let last = LastOpen { folders: roots.to_vec().into_iter().map(Into::into).collect(), front: Some(roots[1].clone().into()) };
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::restore_projects(last.clone(), cx);
        jolt_workbench::open_project(roots[1].clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    // The one in front is loaded, and the others keep their places until they are selected.
    assert_eq!(open(cx), ["(a)", "B", "(c)", "(d)"]);
    assert_eq!(jolt_workbench::last_open(), Some(last));
    assert_eq!(sidebar(cx)[1..], ["  a", "* b", "  c", "  d"]);
    assert_eq!(cx.read(jolt_workbench::projects_to_reopen), [1, 0, 2, 3].map(|index| roots[index].clone()));
    assert!(save_all(cx));
    // Dragging changes the order, which is kept. The projects go on waiting.
    let drag = |from: f32, to: f32, cx: &mut TestAppContext| {
        let place = |row: f32| gpui::point(gpui::px(100.), gpui::px(line_at(row)));
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(place(from), gpui::MouseButton::Left, Default::default());
        for row in [(from + to) / 2., to] {
            cx.simulate_mouse_move(place(row), gpui::MouseButton::Left, Default::default());
        }
        cx.simulate_mouse_up(place(to), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked_with_frame();
    };
    let kept = || jolt_workbench::last_open().expect("they are open").folders;
    drag(3., -0.2, cx);
    assert_eq!(open(cx), ["(d)", "(a)", "B", "(c)"]);
    assert_eq!(kept(), [3, 0, 1, 2].map(|index| roots[index].clone()));
    // Under the last one, which is the nearest.
    drag(0., 6., cx);
    assert_eq!(
        (open(cx), kept()),
        (["(a)", "B", "(c)", "(d)"].map(String::from).to_vec(), roots.iter().map(MachinePathBuf::from).collect::<Vec<_>>())
    );
    // The keyboard does the same, from the project in front.
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(jolt_workbench::SidebarState::Hidden), cx));
    perform("FocusProjectList", window, cx);
    assert_eq!(cx.read(jolt_workbench::sidebar_state), Some(jolt_workbench::SidebarState::Open));
    press("alt-down", cx);
    assert_eq!(open(cx), ["(a)", "(c)", "B", "(d)"]);
    press("alt-up down enter", cx);
    assert_eq!(open(cx), ["(a)", "b", "C", "(d)"]);
    // The list doesn't have the focus any more.
    press("alt-up", cx);
    assert_eq!(open(cx), ["(a)", "b", "C", "(d)"]);
    // Closing one shows the nearest that is loaded, though one that is waiting is nearer.
    perform("CloseProject", window, cx);
    assert_eq!(open(cx), ["(a)", "B", "(d)"]);
    perform("NextProjectWindow", window, cx);
    assert_eq!(open(cx), ["(a)", "b", "D"]);
    // A file from outside goes to the project it is in.
    let file = roots[0].join("text.txt");
    cx.update(|cx| jolt_workbench::open_external(vec![file.into()], jolt_workbench::Origin::CommandLine, false, cx)).expect("it is there");
    cx.run_until_parked_with_frame();
    assert_eq!(open(cx), ["A", "b", "d"]);
    // Typing goes to a project, where Backspace takes a letter back. Without a search Delete closes the project, and the keys stay in
    // the list.
    perform("FocusProjectList", window, cx);
    press("b x backspace enter", cx);
    assert_eq!(open(cx), ["a", "B", "d"]);
    perform("FocusProjectList", window, cx);
    press("delete", cx);
    assert_eq!(open(cx), ["a", "D"]);
    press("up delete", cx);
    assert_eq!(open(cx), ["D"]);
    perform("CloseAllProjects", window, cx);
    assert_eq!((open(cx), jolt_workbench::last_open()), (Vec::new(), Some(LastOpen::default())));
}

#[test]
fn are_found_by_the_field() {
    run_alone("several_projects::searching");
}

#[gpui::test]
#[ignore = "are_found_by_the_field runs it in a process of its own"]
fn searching(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["website", "web", "editor", "old-web", "docs"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), true, cx));
    }
    // The last two were open before.
    roots[3..].iter().for_each(|root| jolt_settings::recent_projects::project_opened(MachinePath::new(root)));
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        for root in &roots[..3] {
            jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
        }
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let list = |cx: &mut TestAppContext| sidebar(cx);
    let all = ["  website", "  web", "* editor", "  docs (closed)", "  old-web (closed)"];
    assert_eq!(list(cx)[1..], all);
    let click = |y: f32, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(100.), gpui::px(y));
        VisualTestContext::from_window(window, cx).simulate_click(place, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
    };
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let write = |text: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_input(text);
        cx.run_until_parked_with_frame();
    };
    // The field is under the toolbar. The project with this very name is the one that Enter opens.
    const FIELD: f32 = 62.;
    click(FIELD, cx);
    write("web", cx);
    assert!(list(cx)[0].ends_with(", 3 found"));
    assert_eq!(list(cx)[1..], ["  website", "  web <", "  old-web (closed)"]);
    press("up", cx);
    assert_eq!(list(cx)[1..], ["  website <", "  web", "  old-web (closed)"]);
    // Escape takes the text away first, and then the focus back.
    press("escape", cx);
    assert_eq!(list(cx)[1..], all);
    press("escape", cx);
    write("web", cx);
    assert_eq!(list(cx)[1..], all);
    click(FIELD, cx);
    write("web", cx);
    press("enter", cx);
    assert_eq!(open(cx), ["website", "WEB", "editor"]);
    assert_eq!(list(cx)[1..], ["  website", "* web", "  editor", "  docs (closed)", "  old-web (closed)"]);
    // What is typed now goes to the project.
    write("doc", cx);
    assert_eq!(list(cx).len(), 6);
    // A closed one opens with a click too.
    click(FIELD, cx);
    write("web", cx);
    // The scratch files have no line then.
    click(line_at(1.), cx);
    assert_eq!(open(cx), ["website", "web", "editor", "OLD-WEB"]);
    // Typing in the list goes to the field, and its folder finds a project too.
    perform("FocusProjectList", window, cx);
    write("docs", cx);
    assert_eq!(list(cx)[1..], ["  docs (closed) <"]);
    write("nothing", cx);
    assert_eq!(list(cx).len(), 1);
    press("enter", cx);
    assert_eq!(list(cx).len(), 1);
    // All of them show again once the list doesn't.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx));
    cx.run_until_parked_with_frame();
    assert_eq!(list(cx)[1..], ["  website", "  web", "  editor", "* old-web", "  docs (closed)"]);
}

#[test]
fn stay_in_the_list_when_closed() {
    run_alone("several_projects::closed");
}

#[gpui::test]
#[ignore = "stay_in_the_list_when_closed runs it in a process of its own"]
fn closed(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["a", "b", "c", "d", "e", "f", "g"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), true, cx));
        jolt_settings::recent_projects::project_opened(MachinePath::new(root));
        // They are in the order of these times.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(roots[0].clone().into(), Showing::InFront, |_, _, _| {}, cx);
        jolt_workbench::open_project(roots[1].clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let list = |cx: &mut TestAppContext| sidebar(cx)[1..].join(",").replace(" (closed)", "-").replace("  ", "");
    let click = |row: f32, button: gpui::MouseButton, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(100.), gpui::px(line_at(row)));
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(place, button, Default::default());
        cx.simulate_mouse_up(place, button, Default::default());
        cx.run_until_parked_with_frame();
    };
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let (left, middle) = (gpui::MouseButton::Left, gpui::MouseButton::Middle);
    // The last three used, and the others on demand.
    assert_eq!(list(cx), "a,* b,g-,f-,e-,Show 2 more");
    click(5., left, cx);
    assert_eq!(list(cx), "a,* b,g-,f-,e-,d-,c-,Show fewer");
    click(7., left, cx);
    assert_eq!(list(cx), "a,* b,g-,f-,e-,Show 2 more");
    // A click opens one, and closing it makes it the one used last.
    click(3., left, cx);
    assert_eq!(list(cx), "a,b,* f,g-,e-,d-,Show 1 more");
    click(2., middle, cx);
    assert_eq!(list(cx), "a,* b,f-,g-,e-,Show 2 more");
    // Closing one that is closed takes it off the list.
    click(2., middle, cx);
    assert_eq!(list(cx), "a,* b,g-,e-,d-,Show 1 more");
    // The arrow of this computer's line takes them all away, and the keys do too.
    let arrow = gpui::point(gpui::px(6. + 12. + 8.), gpui::px(line_at(PLACE)));
    let is_shut = |cx: &mut TestAppContext| sidebar(cx)[0].ends_with(" (shut)");
    for shut in [true, false] {
        VisualTestContext::from_window(window, cx).simulate_click(arrow, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(is_shut(cx), shut);
    }
    perform("FocusProjectList", window, cx);
    // As in any tree: to what the line is in, then collapse that.
    press("left left", cx);
    assert!(is_shut(cx));
    press("right right down down", cx);
    assert!(!is_shut(cx));
    // The keys go on to the next line when theirs goes away, and Enter opens a closed project.
    press("down delete", cx);
    assert_eq!(list(cx), "a,* b,e-,d-,c-");
    press("enter", cx);
    assert_eq!(list(cx), "a,b,* e,d-,c-");
    // One that waits for the next frame to ask whether it is trusted.
    let new = folder.path().join("h");
    std::fs::create_dir(&new).expect("a folder");
    cx.update(|cx| jolt_workbench::open_project(new.into(), Showing::InFront, |_, _, _| {}, cx));
    cx.run_until_parked_with_frame();
    assert_eq!(open(cx).last().map(String::as_str), Some("H"));
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(PerformAction { id: "CloseProject".into() }), cx))
        .expect("it is open");
    cx.run_until_parked();
    assert!(!open(cx).iter().any(|name| name.eq_ignore_ascii_case("h")), "{:?}", open(cx));
}

#[test]
fn are_on_this_computers_home() {
    run_alone("several_projects::at_home");
}

#[gpui::test]
#[ignore = "are_on_this_computers_home runs it in a process of its own"]
fn at_home(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = folder.path();
    let roots = ["a", "b", "c", "d"].map(|name| folder.join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(root), true, cx));
    }
    git(MachinePath::new(folder), &["init", "-q", "-b", "main", "a"]);
    git(MachinePath::new(folder), &["-C", "a", "commit", "-q", "--allow-empty", "-m", "one"]);
    git(MachinePath::new(folder), &["-C", "a", "worktree", "add", "-q", "-b", "fix", "../fix"]);
    jolt_settings::recent_projects::project_opened(MachinePath::new(&roots[2]));
    let open_behind = |root: &MachinePath, cx: &mut TestAppContext| {
        cx.update(|cx| jolt_workbench::open_project(root.to_owned(), Showing::Behind, |_, _, _| {}, cx));
        cx.run_until_parked_with_frame();
    };
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(roots[0].clone().into(), Showing::InFront, |_, _, _| {}, cx);
        jolt_workbench::open_project(roots[1].clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let click = |x: f32, y: f32, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(x), gpui::px(y));
        VisualTestContext::from_window(window, cx).simulate_click(place, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
    };
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let is_in_front = |cx: &mut TestAppContext| sidebar(cx)[0].starts_with("* ");
    assert_eq!((home(cx), is_in_front(cx)), (Vec::new(), false));
    // A click on this computer's line shows its home. The projects stay open, and the next start has the one that was in front.
    let front = jolt_workbench::last_open().and_then(|last| last.front);
    click(100., line_at(PLACE), cx);
    assert_eq!((home(cx), is_in_front(cx)), (["home", "  a +1", "  b", "  c (closed)"].map(String::from).into(), true));
    assert_eq!((open(cx), front.as_ref()), (vec!["a".into(), "b".into()], Some(&MachinePathBuf::from(&roots[1]))));
    assert_eq!(jolt_workbench::last_open().and_then(|last| last.front), front);
    // What acts on the project in front does nothing, and one that opens behind stays there.
    for id in ["CloseProject", "FindInPath", "SaveAll", "ActivateProjectToolWindow"] {
        perform(id, window, cx);
    }
    open_behind(MachinePath::new(&roots[3]), cx);
    assert_eq!((home(cx).len(), open(cx)), (5, vec!["a".into(), "b".into(), "d".into()]));
    // The keys expand and collapse a project with worktrees, close one, and open one.
    press("down right", cx);
    assert_eq!(home(cx)[1..4], ["* a", "    fix (closed)", "  b"]);
    press("down left left", cx);
    assert_eq!(home(cx)[1..3], ["* a +1", "  b"]);
    press("down delete", cx);
    assert_eq!((home(cx)[1..].join(","), open(cx)), ("  a +1,  d,* b (closed),  c (closed)".into(), vec!["a".into(), "d".into()]));
    press("delete", cx);
    assert_eq!(home(cx)[1..].join(","), "  a +1,  d,* c (closed)");
    press("home enter", cx);
    assert_eq!((home(cx), open(cx), is_in_front(cx)), (Vec::new(), vec!["A".into(), "d".into()], false));
    // The folded list has it as its first icon, and it is where the arrow keys begin.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx));
    cx.run_until_parked_with_frame();
    click(24., 40. + 17., cx);
    assert_eq!((home(cx).len(), open(cx)), (4, vec!["a".into(), "d".into()]));
    press("down space", cx);
    assert_eq!(home(cx), [""; 0]);
    click(24., 40. + 17., cx);
    perform("PreviousProjectWindow", window, cx);
    assert_eq!((home(cx), open(cx)), (Vec::new(), vec!["a".into(), "D".into()]));
    perform("FocusProjectList", window, cx);
    press("home enter", cx);
    assert_eq!(home(cx).len(), 4);
    perform("CloseAllProjects", window, cx);
    assert_eq!((home(cx).len(), open(cx)), (4, Vec::new()));
    // Now there is nothing to stay behind.
    open_behind(MachinePath::new(&roots[0]), cx);
    assert_eq!((home(cx), open(cx)), (Vec::new(), vec!["A".into()]));
}

#[test]
fn have_their_changes_on_the_home() {
    run_alone("several_projects::changes_at_home");
}

#[gpui::test]
#[ignore = "have_their_changes_on_the_home runs it in a process of its own"]
fn changes_at_home(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = folder.path();
    let git = |args: &[&str]| git(MachinePath::new(folder), args);
    // One is open, one is closed, and one that isn't trusted has changes too.
    let roots = ["a", "b", "c"].map(|name| folder.join(name));
    for (root, name) in roots.iter().zip(["a", "b", "c"]) {
        git(&["init", "-q", "-b", "main", name]);
        for file in ["one.txt", "two.txt"] {
            std::fs::write(root.join(file), "text\n").expect("a file");
        }
        git(&["-C", name, "add", "."]);
        git(&["-C", name, "commit", "-q", "-m", "one"]);
        git(&["-C", name, "branch", "-q", "upstream"]);
        git(&["-C", name, "branch", "-q", "--set-upstream-to=upstream"]);
        std::fs::write(root.join("one.txt"), "changed\n").expect("a file");
        jolt_settings::recent_projects::project_opened(MachinePath::new(root));
        cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(root), name != "c", cx));
    }
    for message in ["two", "three"] {
        git(&["-C", "b", "commit", "-q", "--allow-empty", "-m", message]);
    }
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx);
        jolt_workbench::open_project(roots[0].clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let click = |x: f32, y: f32, cx: &mut TestAppContext| {
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
        cx.simulate_click(gpui::point(gpui::px(x), gpui::px(y)), gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
    };
    let go_home = |cx: &mut TestAppContext| click(24., 40. + 17., cx);
    let changes = |cx: &mut TestAppContext| -> Vec<String> {
        let rows = cx.read(jolt_workbench::describe_empty);
        let text = |row: &String| row.split('\t').take(3).collect::<Vec<_>>().join("|").replace("  ", "");
        rows[1..].iter().map(text).collect()
    };
    go_home(cx);
    assert_eq!(changes(cx), ["a|main|1 changed file", "c (closed)|main|", "b (closed)|main|1 changed file, 2 to push"]);
    // What others do in the meantime is there the next time.
    std::fs::write(roots[1].join("two.txt"), "changed\n").expect("a file");
    git(&["-C", "b", "branch", "-q", "-f", "upstream", "main~1"]);
    cx.update(|cx| jolt_workbench::open_or_activate(roots[0].clone().into(), cx));
    cx.run_until_parked_with_frame();
    go_home(cx);
    assert_eq!(changes(cx)[2], "b (closed)|main|2 changed files, 1 to push");
    // The link opens the project with its changes. It is where the column begins, in the third row. Above that are the toolbar, the logo,
    // the bars with their texts, and the head.
    let right = 50. + (1280. - 50. + 960.) / 2.;
    let x = right - (8. + 66.) - (8. + 110.) - (8. + 90.) - (8. + 184.) + 10.;
    click(x, 40. + 28. + 40. + 22. + 32. + 22. + 24. + 28. * 2.5, cx);
    assert_eq!(open(cx), ["a", "B"]);
    let shown = window.update(cx, |_, window, cx| jolt_workbench::debug_tool_window(window, "", false, cx)).expect("it is open");
    assert!(shown.as_ref().is_ok_and(|shown| shown.contains("Commit")), "{shown:?}");
}

#[test]
fn keep_their_place_when_pinned() {
    run_alone("several_projects::pinned");
}

#[gpui::test]
#[ignore = "keep_their_place_when_pinned runs it in a process of its own"]
fn pinned(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["a", "b", "c", "d", "e"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        cx.update(|cx| jolt_settings::trusted_projects::set_trusted(MachinePath::new(root), true, cx));
        jolt_settings::recent_projects::project_opened(MachinePath::new(root));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        for root in &roots[..3] {
            jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
        }
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let list = |cx: &mut TestAppContext| {
        let lines = sidebar(cx)[1..].join(",");
        lines.replace(" (closed)", "-").replace(" (pinned)", "!").replace("  ", "")
    };
    // The buttons are there while the mouse is over the line: the pin, and at the end what closes it.
    const PIN: f32 = 229.;
    const CLOSE: f32 = 252.;
    let click = |x: f32, row: f32, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(x), gpui::px(line_at(row)));
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_move(place, None, Default::default());
        cx.run_until_parked_with_frame();
        cx.simulate_click(place, Default::default());
        cx.run_until_parked_with_frame();
    };
    let drag = |from: (f32, f32), to: (f32, f32), cx: &mut TestAppContext| {
        let place = |(x, y): (f32, f32)| gpui::point(gpui::px(x), gpui::px(y));
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(place(from), gpui::MouseButton::Left, Default::default());
        for at in [((from.0 + to.0) / 2., (from.1 + to.1) / 2.), to] {
            cx.simulate_mouse_move(place(at), gpui::MouseButton::Left, Default::default());
        }
        cx.simulate_mouse_up(place(to), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked_with_frame();
    };
    assert_eq!(list(cx), "a,b,* c,e-,d-");
    // Open or closed, they go to the top in the order in which they were pinned. The open ones are in the same order elsewhere.
    click(PIN, 1., cx);
    assert_eq!((list(cx).as_str(), open(cx)), ("b!,a,* c,e-,d-", vec!["b".into(), "a".into(), "C".into()]));
    click(PIN, 4., cx);
    assert_eq!(list(cx), "b!,d!-,a,* c,e-");
    // A closed one stays, and has nothing more to close.
    click(CLOSE, 0., cx);
    assert_eq!((list(cx).as_str(), open(cx)), ("b!-,d!-,a,* c,e-", vec!["a".into(), "C".into()]));
    drag((100., line_at(1.)), (100., line_at(0.) - 6.), cx);
    assert_eq!(list(cx), "d!-,b!-,a,* c,e-");
    // Neither goes among the others.
    drag((100., line_at(0.)), (100., line_at(3.) + 6.), cx);
    drag((100., line_at(3.)), (100., line_at(0.) - 6.), cx);
    assert_eq!(list(cx), "d!-,b!-,a,* c,e-");
    // With the keys the same, and Delete leaves it where it is.
    perform("FocusProjectList", window, cx);
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    press("alt-up up up alt-up alt-down delete", cx);
    assert_eq!(list(cx), "b!-,d!-,* c,a,e-");
    press("up enter", cx);
    assert_eq!((list(cx).as_str(), open(cx)), ("* b!,d!-,c,a,e-", vec!["B".into(), "c".into(), "a".into()]));
    // The folded list has the pinned ones too, closed or not, under this computer's icon and that of the scratch files.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx));
    cx.run_until_parked_with_frame();
    let icon = |row: f32| (24., 40. + 34. * (row + 2.5));
    drag(icon(0.), (24., icon(1.).1 + 10.), cx);
    assert_eq!(list(cx), "d!-,* b!,c,a,e-");
    drag(icon(3.), icon(0.), cx);
    assert_eq!(list(cx), "d!-,* b!,c,a,e-");
    let place = icon(0.);
    VisualTestContext::from_window(window, cx).simulate_click(gpui::point(gpui::px(place.0), gpui::px(place.1)), Default::default());
    cx.run_until_parked_with_frame();
    assert_eq!((list(cx).as_str(), open(cx)), ("* d!,b!,c,a,e-", vec!["D".into(), "b".into(), "c".into(), "a".into()]));
    // The next start has them as they were.
    let kept = jolt_workbench::last_open().expect("they are open").folders;
    assert_eq!(kept, [3, 1, 2, 0].map(|index| roots[index].clone()));
    // Without the pin, an open one is the first of the others, and a closed one goes by when it was used. There the pin is at the end.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx));
    cx.run_until_parked_with_frame();
    click(CLOSE, 0., cx);
    click(PIN, 1., cx);
    assert_eq!(list(cx), "d!-,* b,c,a,e-");
    click(CLOSE, 0., cx);
    assert_eq!(list(cx), "* b,c,a,d-,e-");
}

#[test]
fn have_their_worktrees_below_them() {
    run_alone("several_projects::worktrees");
}

#[gpui::test]
#[ignore = "have_their_worktrees_below_them runs it in a process of its own"]
fn worktrees(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = dunce::canonicalize(folder.path()).expect("its path");
    for name in ["app", "lib"] {
        git(MachinePath::new(&folder), &["init", "-q", "-b", "main", name]);
        git(MachinePath::new(&folder.join(name)), &["commit", "-q", "--allow-empty", "-m", "One"]);
        cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(&folder.join(name)), true, cx));
    }
    let app = folder.join("app");
    let agent = app.join(".claude/worktrees/agent-a074cbb1");
    // Every one is used later than the one before it.
    let add = |path: &MachinePath, branch: &str| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        git(MachinePath::new(&app), &["worktree", "add", "-q", &path.display().to_string(), "-b", branch]);
        cx.update(|cx| trusted_projects::set_trusted(path, true, cx));
    };
    for name in ["one", "two", "three"] {
        add(MachinePath::new(&folder.join(name)), &format!("fix/{name}"));
    }
    add(MachinePath::new(&agent), "worktree-agent-a074cbb1");
    git(MachinePath::new(&agent), &["commit", "-q", "--allow-empty", "-m", "Skip empty lines"]);
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        for root in [&app, &folder.join("lib")] {
            jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
        }
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let list = |cx: &mut TestAppContext| {
        cx.run_until_parked_with_frame();
        sidebar(cx)[1..].join("\n").replace(" (closed)", "-")
    };
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let show = |root: &MachinePath, cx: &mut TestAppContext| {
        cx.update(|cx| jolt_workbench::open_project(root.to_owned(), Showing::InFront, |_, _, _| {}, cx));
        cx.run_until_parked_with_frame();
    };
    // Those that Jolt hasn't opened don't make the list longer.
    assert_eq!(list(cx), "  app main +4\n* lib main");
    perform("FocusProjectList", window, cx);
    press("up right", cx);
    // Those used last, one with a generated name by what was committed in it.
    let used = ["  app main", "    Skip empty lines-", "    fix/three-", "    fix/two-", "    Show All 4", "* lib main"];
    assert_eq!(list(cx), used.join("\n"));
    // The others are on a page, whose line is marked, or the project's if that is collapsed.
    press("down down down down enter", cx);
    let page = ["  app main", "    Skip empty lines-", "    fix/three-", "    fix/two-", "*   Show All 4", "  lib main"];
    assert_eq!(list(cx), page.join("\n"));
    assert_eq!(home(cx)[1..], ["  Skip empty lines", "  One", "  One", "  One"]);
    perform("FocusProjectList", window, cx);
    press("left left", cx);
    assert_eq!(list(cx), "* app main +4\n  lib main");
    show(MachinePath::new(&folder.join("lib")), cx);
    assert_eq!((list(cx), home(cx).len()), ("  app main +4\n* lib main".into(), 0));

    // One that opens is in view, and goes first. The projects are in the order of the list.
    show(MachinePath::new(&folder.join("one")), cx);
    let opened = ["  app main", "*   fix/one", "    Skip empty lines-", "    fix/three-", "    Show All 4", "  lib main"];
    assert_eq!((list(cx), open(cx)), (opened.join("\n"), vec!["app".into(), "ONE".into(), "lib".into()]));
    // While the project is collapsed, it is marked instead.
    perform("FocusProjectList", window, cx);
    press("left left", cx);
    assert_eq!(list(cx), "* app main +4\n  lib main");
    show(MachinePath::new(&folder.join("lib")), cx);
    show(MachinePath::new(&folder.join("one")), cx);
    assert_eq!(list(cx), "* app main +4\n  lib main");
    // The folded list has the open ones beside their project.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx));
    perform("FocusProjectList", window, cx);
    press("up enter", cx);
    assert_eq!(open(cx), ["APP", "one", "lib"]);
    press("escape", cx);
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx));

    // A project whose worktree is open stays, and goes with it.
    cx.update(|cx| jolt_workbench::open_or_activate(app.clone().into(), cx));
    perform("CloseProject", window, cx);
    assert_eq!((list(cx), open(cx)), ("* app main- +4\n  lib main".into(), vec!["ONE".into(), "lib".into()]));
    perform("FocusProjectList", window, cx);
    press("down alt-up", cx);
    assert_eq!((list(cx), open(cx)), ("  lib main\n* app main- +4".into(), vec!["lib".into(), "ONE".into()]));
    perform("CloseProject", window, cx);
    assert_eq!(list(cx), "* lib main\n  app main- +4");

    // The field finds worktrees too, by their branch and folder, but not all of a project by its name.
    find("a074", window, cx);
    assert_eq!(list(cx), "  Skip empty lines- <");
    press("escape", cx);
    find("app", window, cx);
    assert_eq!(list(cx), "  app main- <");
    press("escape", cx);

    // Others make and delete them.
    show(MachinePath::new(&app), cx);
    let is_recent = |name: &str| jolt_settings::recent_projects::recent_projects().iter().any(|recent| recent.path == folder.join(name));
    assert!(is_recent("one"));
    git(MachinePath::new(&app), &["worktree", "remove", "../two"]);
    git(MachinePath::new(&app), &["worktree", "remove", "../three"]);
    std::fs::remove_dir_all(folder.join("one")).expect("it goes");
    show(MachinePath::new(&folder.join("lib")), cx);
    assert_eq!(list(cx), "* lib main\n  app main +1");
    // Without its folder it can't be told whose worktree one was, and it would be in the list as a project.
    assert!(!is_recent("one") && is_recent("lib"));
}

#[test]
fn can_be_in_groups() {
    run_alone("several_projects::grouped");
}

/// The lines of the list after this computer's, each with a dot for each line that it is in.
fn lines(cx: &TestAppContext) -> String {
    let line = |line: &String| {
        let name = line[2..].trim_start();
        let depth = (line.len() - 2 - name.len()) / 2;
        format!("{}{}{name}", if line.starts_with('*') { "*" } else { "" }, ".".repeat(depth)).replace(" (closed)", "-")
    };
    let lines: Vec<_> = sidebar(cx)[1..].iter().map(line).collect();
    lines.join(" ").replace(" (pinned)", "!")
}

#[gpui::test]
#[ignore = "can_be_in_groups runs it in a process of its own"]
fn grouped(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let roots = ["a", "b", "c", "d", "e"].map(|name| folder.path().join(name));
    for root in &roots {
        std::fs::create_dir(root).expect("a folder");
        cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(root), true, cx));
        jolt_settings::recent_projects::project_opened(MachinePath::new(root));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx);
        for root in &roots[..3] {
            jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
        }
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let press = |keys: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
    };
    let write = |text: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).simulate_input(text);
        cx.run_until_parked_with_frame();
    };
    let new_group = |cx: &mut TestAppContext| {
        cx.update(jolt_workbench::new_project_group);
        cx.run_until_parked_with_frame();
    };
    let at = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
    let drag = |from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>, cx: &mut TestAppContext| {
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        for at in [(from + to) / 2., to] {
            cx.simulate_mouse_move(at, gpui::MouseButton::Left, Default::default());
        }
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked_with_frame();
    };
    // From the middle of a line to so much below that of another one.
    let drag_line = |from: usize, to: usize, below: f32, cx: &mut TestAppContext| {
        drag(at(110., line_at(from as f32)), at(110., line_at(to as f32) + below), cx);
    };
    let click = |x: f32, y: f32, cx: &mut TestAppContext| {
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_move(at(x, y), None, Default::default());
        cx.simulate_click(at(x, y), Default::default());
        cx.run_until_parked_with_frame();
    };
    let double_click = |x: f32, y: f32, cx: &mut TestAppContext| {
        let mut cx = VisualTestContext::from_window(window, cx);
        for click_count in [1, 2] {
            let (button, position, modifiers) = (gpui::MouseButton::Left, at(x, y), Default::default());
            cx.simulate_mouse_move(position, None, modifiers);
            cx.simulate_event(gpui::MouseDownEvent { button, position, modifiers, click_count, first_mouse: false });
            cx.simulate_event(gpui::MouseUpEvent { button, position, modifiers, click_count });
            cx.run_until_parked();
        }
    };
    // A new one is named in its line, which shows then. Escape and an empty name leave the one it has.
    new_group(cx);
    assert_eq!(cx.read(jolt_workbench::sidebar_state), Some(SidebarState::Open));
    write("Games", cx);
    press("enter", cx);
    new_group(cx);
    write("x", cx);
    press("escape", cx);
    new_group(cx);
    press("backspace enter", cx);
    assert_eq!(lines(cx), "Games/ New Group/ New Group 2/ a b *c e- d-");
    // Projects go into them, open or not, wherever they are dropped on the line, and beside those that are there.
    drag_line(3, 0, -6., cx);
    drag_line(6, 0, 10., cx);
    assert_eq!(lines(cx), "Games/ .a .e- New Group/ New Group 2/ b *c d-");
    drag_line(5, 1, 6., cx);
    assert_eq!(lines(cx), "Games/ .a .b .e- New Group/ New Group 2/ *c d-");
    assert_eq!(open(cx), ["a", "b", "C"]);
    // A group goes into another one, or above it.
    drag_line(5, 4, 5., cx);
    drag_line(4, 0, -6., cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ Games/ .a .b .e- *c d-");
    drag_line(6, 1, 5., cx);
    // But not into what is in it.
    drag_line(0, 1, 5., cx);
    assert_eq!(
        (lines(cx).as_str(), open(cx)),
        ("New Group/ .New Group 2/ *..c Games/ .a .b .e- d-", vec!["C".into(), "a".into(), "b".into()])
    );
    // A click shows what is in it. The projects stay open, and only the arrow collapses it.
    let page = |cx: &TestAppContext| cx.read(jolt_workbench::describe_empty).join("; ");
    click(110., line_at(3.), cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ ..c *Games/ .a .b .e- d-");
    assert!(page(cx).starts_with("group Games;   a"), "{}", page(cx));
    click(110., line_at(0.), cx);
    assert_eq!((page(cx).as_str(), open(cx).join(" ").as_str()), ("group New Group;   New Group 2 +1\t\t\t\t", "c a b"));
    // A double click also collapses or expands it.
    double_click(110., line_at(3.), cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ ..c *Games/ +3 d-");
    double_click(110., line_at(3.), cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ ..c *Games/ .a .b .e- d-");
    click(110., line_at(0.), cx);
    // The groups in it have rows there.
    press("down enter", cx);
    assert!(page(cx).starts_with("group New Group / New Group 2;"), "{}", page(cx));
    assert_eq!(lines(cx), "New Group/ *.New Group 2/ ..c Games/ .a .b .e- d-");
    click(110., line_at(2.), cx);
    // A collapsed one stands for what is in front, and has the number of its projects.
    click(ARROW, line_at(0.), cx);
    assert_eq!(lines(cx), "*New Group/ +1 Games/ .a .b .e- d-");
    // The folded list has them too, where the first is a tile and the second a frame with a head.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Folded), cx));
    cx.run_until_parked_with_frame();
    const RAIL: f32 = 40. + 34.;
    let head = RAIL + 34. * 2. + 2. + 9.;
    click(24., head, cx);
    assert_eq!(lines(cx), "*New Group/ +1 Games/ +3 d-");
    // A tile shows its page, and a double click, its menu or the keys expand it.
    double_click(24., RAIL + 34. * 2.5, cx);
    assert_eq!(lines(cx), "New Group/ +1 *Games/ .a .b .e- d-");
    // On the arrow over what is in it, both clicks collapse it.
    double_click(24., head, cx);
    assert_eq!(lines(cx), "New Group/ +1 *Games/ +3 d-");
    click(24., RAIL + 34. * 2.5, cx);
    assert_eq!(lines(cx), "New Group/ +1 *Games/ +3 d-");
    perform("FocusProjectList", window, cx);
    press("up right", cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ ..c *Games/ +3 d-");
    press("down down enter", cx);
    assert_eq!(lines(cx), "New Group/ .New Group 2/ *..c Games/ +3 d-");
    click(24., RAIL + 34. + 2. + 9., cx);
    // With the tile of the second one below that of the first.
    drag(at(24., RAIL + 34. * 2.5), at(24., RAIL + 34. * 1.5 - 12.), cx);
    assert_eq!(lines(cx), "Games/ +3 *New Group/ +1 d-");
    // The keys: F2 names, Alt with an arrow moves among those beside it, and Delete asks about one that has projects.
    cx.update(|cx| jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx));
    perform("FocusProjectList", window, cx);
    press("f2", cx);
    write("Tools", cx);
    press("enter alt-up right down", cx);
    assert_eq!(lines(cx), "Tools/ .New Group 2/ *..c Games/ +3 d-");
    press("delete", cx);
    assert_eq!(cx.windows().len(), 2);
    let question = cx.windows()[1];
    VisualTestContext::from_window(question, cx).simulate_keystrokes("enter");
    cx.run_until_parked_with_frame();
    assert_eq!((cx.windows().len(), lines(cx).as_str()), (1, "Tools/ *.c Games/ +3 d-"));
    // The page of a deleted one gives way to that of the one around it, or to this computer's home.
    new_group(cx);
    press("enter", cx);
    click(110., line_at(3.), cx);
    assert_eq!(page(cx), "group New Group");
    perform("FocusProjectList", window, cx);
    press("delete", cx);
    assert!(page(cx).starts_with("home;"), "{}", page(cx));
    click(110., line_at(1.), cx);
    // The search finds what is in a collapsed one, also by its name.
    find("games", window, cx);
    assert_eq!(lines(cx), "a < b e-");
    press("escape", cx);
    assert_eq!(lines(cx), "Tools/ *.c Games/ +3 d-");
    // Out of its group on this computer's line, where it is pinned then.
    drag(at(110., line_at(1.)), at(110., line_at(PLACE)), cx);
    assert_eq!(lines(cx), "Tools/ Games/ +3 *c! d-");
    // The next start has them, and the open projects in their order.
    let kept = jolt_workbench::last_open().expect("they are open").folders;
    assert_eq!(kept, [0, 1, 2].map(|index| roots[index].clone()));
}

/// Types in the empty field over the list.
fn find(text: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_click(gpui::point(gpui::px(100.), gpui::px(62.)), Default::default());
    cx.simulate_input(text);
    cx.run_until_parked_with_frame();
}

#[test]
fn have_a_page_with_all_worktrees() {
    run_alone("several_projects::all_worktrees");
}

#[gpui::test]
#[ignore = "have_a_page_with_all_worktrees runs it in a process of its own"]
fn all_worktrees(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = dunce::canonicalize(folder.path()).expect("its path");
    git(MachinePath::new(&folder), &["init", "-q", "-b", "main", "app"]);
    let app = folder.join("app");
    git(MachinePath::new(&app), &["commit", "-q", "--allow-empty", "-m", "One"]);
    for name in ["one", "two", "three", "four", "five"] {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let path = folder.join(name);
        git(MachinePath::new(&app), &["worktree", "add", "-q", &path.display().to_string(), "-b", &format!("fix/{name}")]);
    }
    let made = |name: &str| folder.join(name).exists();
    git(MachinePath::new(&folder.join("one")), &["commit", "-q", "--allow-empty", "-m", "Round the amounts"]);
    std::fs::write(folder.join("two/new.txt"), "text\n").expect("a file");
    git(MachinePath::new(&app), &["worktree", "lock", "../three"]);
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..8 {
            cx.run_until_parked_with_frame();
        }
    };
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(app.clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    settle(cx);
    let window = cx.windows()[0];
    let press = |keys: &str, cx: &mut TestAppContext| {
        let front = *cx.windows().last().expect("a window");
        VisualTestContext::from_window(front, cx).simulate_keystrokes(keys);
        settle(cx);
    };
    // The page, with the column of the changes behind the messages.
    let page = |cx: &TestAppContext| -> Vec<String> {
        let rows = cx.read(jolt_workbench::describe_empty);
        let row = |row: &String| {
            let cells: Vec<_> = row.split('\t').collect();
            if cells.len() < 3 { row.clone() } else { format!("{} | {} | {}", cells[0], cells[1], cells[2]).trim_end().to_owned() }
        };
        rows.iter().map(row).collect()
    };
    let show = |cx: &mut TestAppContext| {
        perform("FocusProjectList", window, cx);
        press("right down down down down enter", cx);
    };

    // In safe mode git doesn't run, so it isn't told which are merged.
    show(cx);
    let rows = page(cx);
    assert_eq!((rows[0].as_str(), rows.len()), ("worktrees of app", 6));
    assert!(rows[1..].iter().all(|row| row.ends_with(" |")), "{rows:?}");
    cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(&app), true, cx));
    settle(cx);
    let rows = page(cx);
    assert_eq!(rows[0], "worktrees of app, *All 5, Not Merged 1, Merged 4");
    let has = |row: &str, cx: &TestAppContext| page(cx).iter().any(|shown| shown.trim_start_matches(['*', ' ']) == row);
    for row in ["Round the amounts | fix/one |", "One | fix/two | 1 changed file, Merged", "One | fix/three | Merged"] {
        assert!(has(row, cx), "{row}: {:?}", page(cx));
    }

    // Typing looks for a message, a branch or a folder, and Enter opens the first one found.
    VisualTestContext::from_window(window, cx).simulate_input("amounts");
    settle(cx);
    let found = page(cx);
    assert_eq!(found, ["worktrees of app, *All 5, Not Merged 1, Merged 4, \"amounts\"", "* Round the amounts | fix/one |"]);
    press("escape", cx);
    assert_eq!(page(cx).len(), 6);
    VisualTestContext::from_window(window, cx).simulate_input("fix/f");
    settle(cx);
    assert_eq!(page(cx).len(), 3);
    press("down enter", cx);
    let opened = open(cx);
    assert_eq!((opened.len(), page(cx).len()), (2, 0));
    let opened = opened[1].to_lowercase();
    assert!(["four", "five"].contains(&opened.as_str()));

    // Those that are open, locked or have changes stay, and one that isn't merged isn't asked about.
    cx.update(|cx| jolt_workbench::open_or_activate(app.clone().into(), cx));
    settle(cx);
    show(cx);
    let first = page(cx)[1].clone();
    assert!(first.contains(&format!("fix/{opened}")), "{first}");
    let delete = |cx: &mut TestAppContext| {
        // The last button over the table, at the right of the page.
        let width =
            window.update(cx, |_, window, _| window.viewport_size().width).expect("it is open") - cx.read(jolt_workbench::sidebar_width);
        let place =
            gpui::point(cx.read(jolt_workbench::sidebar_width) + (width + width.min(gpui::px(1008.))) / 2. - gpui::px(80.), gpui::px(82.));
        VisualTestContext::from_window(window, cx).simulate_click(place, Default::default());
        settle(cx);
        let question = cx.windows().last().and_then(|front| front.downcast::<jolt_ui::alert_dialog::AlertDialog>());
        question.expect("the question").read_with(cx, |dialog, _| dialog.message()).expect("it is open")
    };
    let said = delete(cx);
    assert_eq!(said, "Delete 1 worktree?\nIts commits are in main. Kept: 1 open, 1 with changed files, 1 locked.");
    press("escape", cx);
    let other = if opened == "four" { "five" } else { "four" };
    assert!(made(other));
    delete(cx);
    press("enter", cx);
    assert_eq!(["one", "two", "three", &opened, other].map(made), [true, true, true, true, false]);
    let has_branch = |name: &str| app.join(".git/refs/heads/fix").join(name).exists();
    assert_eq!([has_branch(other), has_branch(&opened)], [false, true]);
    assert_eq!(page(cx)[0], "worktrees of app, *All 4, Not Merged 1, Merged 3");
    assert_eq!(delete(cx), "No worktrees to delete.\nKept: 1 open, 1 with changed files, 1 locked.");
    press("enter", cx);

    // Trusting all of them can be undone: one that was asked about before has its own answer.
    let shared = app.join(".git");
    let state = |name: &str| trusted_projects::state(MachinePath::new(&folder.join(name)));
    cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(&folder.join("one")), true, cx));
    cx.update(|cx| trusted_projects::set_worktrees_trusted(MachinePath::new(&shared), true, cx));
    settle(cx);
    assert!(page(cx)[0].ends_with(", all trusted"));
    assert_eq!([state("one"), state("two")], [TrustedState::Yes; 2]);
    cx.update(|cx| trusted_projects::set_worktrees_trusted(MachinePath::new(&shared), false, cx));
    settle(cx);
    assert!(!page(cx)[0].ends_with(", all trusted"));
    assert_eq!([state("one"), state("two")], [TrustedState::Yes, TrustedState::Unsure]);

    // Deleting the selected one selects the one that takes its place.
    show(cx);
    let selected = |cx: &TestAppContext| page(cx).iter().position(|row| row.starts_with('*'));
    let at = page(cx).iter().position(|row| row.contains("fix/one")).expect("its row");
    press("home", cx);
    (1..at).for_each(|_| press("down", cx));
    assert_eq!(selected(cx), Some(at));
    press("delete", cx);
    press("enter", cx);
    assert!(!made("one"));
    assert_eq!((page(cx).len(), selected(cx)), (4, Some(at.min(3))));
}

#[test]
fn make_worktrees() {
    run_alone("several_projects::new_worktree");
}

#[gpui::test]
#[ignore = "make_worktrees runs it in a process of its own"]
fn new_worktree(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let folder = dunce::canonicalize(folder.path()).expect("its path");
    git(MachinePath::new(&folder), &["init", "-q", "-b", "main", "app"]);
    let app = folder.join("app");
    git(MachinePath::new(&app), &["commit", "-q", "--allow-empty", "-m", "One"]);
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..6 {
            cx.run_until_parked_with_frame();
        }
    };
    cx.update(|cx| {
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(app.clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    settle(cx);
    let window = cx.windows()[0];
    let press = |keys: &str, cx: &mut TestAppContext| {
        let front = *cx.windows().last().expect("a window");
        VisualTestContext::from_window(front, cx).simulate_keystrokes(keys);
        settle(cx);
    };
    // In safe mode git doesn't run.
    perform("Git.CreateNewWorkingTree", window, cx);
    assert_eq!(cx.windows().len(), 1);
    cx.update(|cx| trusted_projects::set_trusted(MachinePath::new(&app), true, cx));
    settle(cx);

    // Git gives a branch to a second worktree only if it is told to.
    perform("Git.CreateNewWorkingTree", window, cx);
    settle(cx);
    assert_eq!(cx.windows().len(), 2);
    press("enter", cx);
    assert_eq!((cx.windows().len(), open(cx)), (2, vec!["APP".to_owned()]));
    press("escape", cx);
    assert!(!folder.join("app-main").exists());
    perform("Git.CreateNewWorkingTree", window, cx);
    settle(cx);
    press("enter", cx);
    press("enter", cx);
    // An existing branch is asked about, whether it is trusted.
    assert_eq!(trusted_projects::state(MachinePath::new(&folder.join("app-main"))), TrustedState::Unsure);
    assert_eq!(open(cx), ["app", "APP-MAIN"]);
    press("escape", cx);

    // A new branch from one that is trusted isn't asked about.
    cx.update(|cx| jolt_workbench::open_or_activate(app.clone().into(), cx));
    settle(cx);
    perform("Git.CreateNewWorkingTree", window, cx);
    settle(cx);
    // From the default button, which has Cancel after it if not on macOS, to the branch's field.
    press(if cfg!(target_os = "macos") { "tab tab tab" } else { "tab tab tab tab" }, cx);
    VisualTestContext::from_window(*cx.windows().last().expect("the dialog"), cx).simulate_input("fix/one two");
    settle(cx);
    press("enter", cx);
    let made = folder.join("app-one-two");
    assert_eq!((open(cx), cx.windows().len()), (vec!["app".to_owned(), "app-main".to_owned(), "APP-ONE-TWO".to_owned()], 1));
    assert_eq!(trusted_projects::state(MachinePath::new(&made)), TrustedState::Yes);
    assert_eq!(std::fs::read_to_string(app.join(".git/worktrees/app-one-two/HEAD")).expect("its branch"), "ref: refs/heads/fix/one-two\n");

    // Deleted from the menu of its line: what isn't saved goes with it, and the repository's own folder comes to the front.
    std::fs::write(made.join("text.txt"), "text\n").expect("a file");
    let delete = |branch: &str, keys: &str, cx: &mut TestAppContext| {
        let lines = sidebar(cx);
        let row = lines[1..].iter().position(|line| line.contains(branch)).expect("its line");
        let place = gpui::point(gpui::px(100.), gpui::px(line_at(row as f32)));
        let mut list = VisualTestContext::from_window(window, cx);
        list.simulate_mouse_down(place, gpui::MouseButton::Right, Default::default());
        list.simulate_mouse_up(place, gpui::MouseButton::Right, Default::default());
        settle(cx);
        let marked = |cx: &mut TestAppContext| sidebar(cx).iter().position(|line| line.ends_with(" (menu)"));
        assert_eq!(marked(cx), Some(row + 1));
        // The menu has its keys from the window that it is over.
        VisualTestContext::from_window(window, cx).simulate_keystrokes("up enter");
        settle(cx);
        let question = cx.windows().last().and_then(|front| front.downcast::<jolt_ui::alert_dialog::AlertDialog>());
        assert!(question.is_some());
        assert_eq!(marked(cx), None);
        press(keys, cx);
    };
    delete("fix/one-two", "escape", cx);
    assert!(made.exists());
    delete("fix/one-two", "shift-tab space enter", cx);
    assert_eq!((made.exists(), open(cx)), (false, vec!["APP".to_owned(), "app-main".to_owned()]));
    assert_eq!(trusted_projects::state(MachinePath::new(&made)), TrustedState::Unsure);
    assert!(!app.join(".git/refs/heads/fix/one-two").exists());
    assert!(!sidebar(cx).iter().any(|line| line.contains("one-two")));
}

#[test]
fn have_the_scratch_files_over_them() {
    run_alone("several_projects::scratch");
}

#[gpui::test]
#[ignore = "have_the_scratch_files_over_them runs it in a process of its own"]
fn scratch(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let root = folder.path().join("a");
    std::fs::create_dir(&root).expect("a folder");
    cx.update(|cx| {
        trusted_projects::set_trusted(MachinePath::new(&root), true, cx);
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let click = |row: f32, cx: &mut TestAppContext| {
        let place = gpui::point(gpui::px(100.), gpui::px(line_at(row)));
        VisualTestContext::from_window(window, cx).simulate_click(place, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
    };
    let list = |cx: &TestAppContext| cx.read(jolt_workbench::describe_sidebar)[1..].to_vec();
    let new_menu = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            jolt_workbench::main_menu::catch_up(cx);
            let entries = jolt_workbench::main_menu::group_entries("NewElementInMenuGroup", cx).expect("the group is known");
            let id = |entry| if let jolt_ui::popup_menu::MenuEntry::Item(item) = entry { Some(item.id.to_string()) } else { None };
            entries.into_iter().filter_map(id).collect::<Vec<_>>()
        })
    };
    let scratches = jolt_settings::scratch_folder().expect("the settings have a folder");
    assert_eq!((list(cx), scratches.exists()), (vec!["  Scratch".into(), "* a".into()], false));
    assert_eq!(new_menu(cx), ["NewFile", "NewScratchFile", "NewDir"]);

    // They open as a project does, which is neither asked about nor one of the recent ones.
    click(SCRATCH, cx);
    assert_eq!((list(cx), open(cx)), (vec!["* Scratch".into(), "  a".into()], vec!["SCRATCH".into(), "a".into()]));
    assert_eq!((scratches.is_dir(), trusted_projects::state(MachinePath::new(&scratches))), (true, TrustedState::Yes));
    // New offers one way to make a file there.
    assert_eq!(new_menu(cx), ["NewFile", "NewDir"]);
    let recent = || jolt_settings::recent_projects::recent_projects().into_iter().map(|project| project.path).collect::<Vec<_>>();
    assert_eq!(recent(), [root.as_path()]);
    assert_eq!(jolt_workbench::last_open().and_then(|last| last.front), Some(scratches.clone()).map(Into::into));
    // The next project is the one that isn't in front, and the one after that is itself.
    for _ in 0..2 {
        perform("NextProjectWindow", window, cx);
        assert_eq!(open(cx), ["Scratch", "A"]);
    }

    // The home has those changed last.
    std::fs::create_dir(scratches.join("sql")).expect("a folder");
    std::fs::write(scratches.join("sql/due.sql"), "select 1;").expect("a file");
    click(PLACE, cx);
    assert_eq!(home(cx), ["home", "  a", "scratch due.sql sql"]);
    // A new one is asked about in their window.
    perform("NewScratchFile", window, cx);
    assert_eq!((list(cx), home(cx).len()), (vec!["* Scratch".into(), "  a".into()], 0));
    VisualTestContext::from_window(window, cx).simulate_keystrokes("escape");

    // They are found by name.
    find("scr", window, cx);
    assert_eq!(list(cx), ["* Scratch <"]);
    VisualTestContext::from_window(window, cx).simulate_keystrokes("escape");
    cx.run_until_parked_with_frame();
    // The home comes after the last project, not they, and after them the project.
    perform("CloseProject", window, cx);
    assert_eq!((list(cx), open(cx)), (vec!["  Scratch".into(), "* a".into()], vec!["A".into()]));
    click(SCRATCH, cx);
    click(0., cx);
    perform("CloseProject", window, cx);
    assert_eq!((home(cx)[0].as_str(), open(cx)), ("home", vec!["Scratch".into()]));
}

#[test]
fn leave_files_opened_alone_to_scratch() {
    run_alone("several_projects::opened_alone");
}

#[gpui::test]
#[ignore = "leave_files_opened_alone_to_scratch runs it in a process of its own"]
fn opened_alone(cx: &mut TestAppContext) {
    let Some(folder) = own_folder() else { return };
    start(&folder, "Islands Dark", cx);
    let root = folder.path().join("a");
    let away = folder.path().join("downloads");
    for folder in [&root, &away] {
        std::fs::create_dir(folder).expect("a folder");
    }
    let [inside, first, second] = [root.join("in.txt"), away.join("first.txt"), away.join("second.json")];
    for file in [&inside, &first, &second] {
        std::fs::write(file, "text").expect("a file");
    }
    cx.update(|cx| {
        trusted_projects::set_trusted(MachinePath::new(&root), true, cx);
        jolt_workbench::set_sidebar_state(Some(SidebarState::Open), cx);
        jolt_workbench::open_project(root.clone().into(), Showing::InFront, |_, _, _| {}, cx);
    });
    cx.run_until_parked_with_frame();
    let window = cx.windows()[0];
    let open_files = |files: &[&std::path::PathBuf], origin, cx: &mut TestAppContext| {
        let files = files.iter().map(|file| file.to_path_buf().into()).collect();
        cx.update(|cx| jolt_workbench::open_external(files, origin, false, cx)).expect("they are there");
        cx.run_until_parked_with_frame();
    };
    // Without the folders.
    let tree = |cx: &TestAppContext| -> Vec<String> {
        let rows = cx.read(jolt_workbench::describe_project_view);
        rows.iter().map(|row| row.trim().split('\t').next().unwrap_or_default().to_owned()).collect()
    };
    // Chooses `action` in the menu of the row with this name; without one it only tells the menu's actions on files.
    let choose = |name: &str, action: &str, cx: &mut TestAppContext| {
        let row = tree(cx).iter().position(|row| row.trim_start_matches("* ") == name).expect("it is in the tree");
        // The rows are 24 high, the first one's middle is at 100.
        let place = gpui::point(gpui::px(420.), gpui::px(100. + 24. * row as f32));
        let mut window = VisualTestContext::from_window(window, cx);
        window.simulate_mouse_down(place, gpui::MouseButton::Right, Default::default());
        window.simulate_mouse_up(place, gpui::MouseButton::Right, Default::default());
        cx.run_until_parked_with_frame();
        let chosen = cx.update(|cx| jolt_ui::popup_menu::choose_open(action, cx));
        cx.run_until_parked_with_frame();
        chosen
    };
    const REMOVE: &str = "Scratch.RemoveFromOpenedFiles";
    let rows = |rows: &[&str]| rows.iter().map(|row| row.to_string()).collect::<Vec<_>>();

    // Nothing is listed before.
    cx.update(|cx| {
        jolt_workbench::open_project(jolt_settings::scratch_folder().expect("a folder").into(), Showing::InFront, |_, _, _| {}, cx)
    });
    cx.run_until_parked_with_frame();
    assert_eq!(tree(cx), rows(&["* Scratch"]));
    // One in an open project goes there, from wherever it is opened, and any other one to the scratch files.
    use jolt_workbench::Origin::{CommandLine, FileManager};
    for origin in [FileManager, CommandLine] {
        open_files(&[&inside], origin, cx);
        assert_eq!(open(cx), ["Scratch", "A"]);
        open_files(&[&first], origin, cx);
        assert_eq!((open(cx), tree(cx)), (rows(&["SCRATCH", "a"]), rows(&["* Scratch", "Opened Files", "first.txt"])));
    }
    // The newest is at the top, and one opened again stays where it is.
    open_files(&[&second], FileManager, cx);
    open_files(&[&first], FileManager, cx);
    assert_eq!(tree(cx), rows(&["* Scratch", "Opened Files", "second.json", "first.txt"]));
    // It is the real file. A tab that closes leaves it in the list.
    VisualTestContext::from_window(window, cx).simulate_input("more ");
    perform("SaveAll", window, cx);
    assert_eq!(std::fs::read_to_string(&first).expect("the file").trim_end(), "more text");
    perform("CloseContent", window, cx);
    assert_eq!(tree(cx).len(), 4);

    // Taken off the list, the file closes and stays on the disk. A scratch file has no such action.
    let own = jolt_settings::scratch_folder().expect("a folder").join("own.txt");
    std::fs::write(&own, "").expect("a file");
    open_files(&[&own, &second], CommandLine, cx);
    perform("Synchronize", window, cx);
    assert_eq!(tree(cx), rows(&["* Scratch", "own.txt", "Opened Files", "second.json", "first.txt"]));
    assert!(!choose("own.txt", REMOVE, cx));
    VisualTestContext::from_window(window, cx).simulate_keystrokes("escape");
    assert!(choose("second.json", REMOVE, cx));
    assert_eq!((tree(cx).len(), second.is_file()), (4, true));
    assert!(tree(cx).iter().all(|row| !row.contains("second")));
    // One that is gone isn't listed, and is again once it is back.
    let kept = folder.path().join("kept");
    std::fs::rename(&first, &kept).expect("it moves");
    open_files(&[&second], CommandLine, cx);
    perform("Synchronize", window, cx);
    assert!(tree(cx).iter().all(|row| !row.contains("first")), "{:?}", tree(cx));
    std::fs::rename(&kept, &first).expect("it moves");
    perform("Synchronize", window, cx);
    assert!(tree(cx).iter().any(|row| row.contains("first")), "{:?}", tree(cx));

    // The next time they are there too.
    perform("CloseProject", window, cx);
    assert_eq!(open(cx), ["A"]);
    cx.update(|cx| {
        jolt_workbench::open_project(jolt_settings::scratch_folder().expect("a folder").into(), Showing::InFront, |_, _, _| {}, cx)
    });
    cx.run_until_parked_with_frame();
    assert_eq!(tree(cx), rows(&["* Scratch", "own.txt", "Opened Files", "second.json", "first.txt"]));
}

/// Saves the files of all projects, and whether that went well.
fn save_all(cx: &mut TestAppContext) -> bool {
    let answer = std::rc::Rc::new(std::cell::Cell::new(None));
    let saved = answer.clone();
    cx.update(|cx| jolt_workbench::save_all(cx, move |is_saved, _| saved.set(Some(is_saved))));
    cx.run_until_parked_with_frame();
    answer.get().expect("an answer")
}
