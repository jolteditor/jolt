// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/CommandLineProcessor.kt
// - platform/platform-impl/src/com/intellij/ide/CommandLineProcessorResult.kt
// - platform/platform-impl/src/com/intellij/ide/impl/ProjectUtil.kt (`openOrImportFilesAsync`)
// - platform/platform-impl/src/com/intellij/platform/PlatformProjectOpenProcessor.kt

//! Opens the folders and files that come from outside Jolt: the command line, another start of the program, or the system's
//! file manager. Unlike in IntelliJ, a file that is in no open project doesn't go to the one last used, but to the scratch files
//! ([`crate::opened_files`]).

use std::path::PathBuf;

use gpui::{App, Global, WindowId};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::{OpenProjects, Showing, Workbench};

/// A folder or file to open. In a file the caret goes to `line`, which starts at 1, and `column`, which starts at 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalPath {
    /// The files that other programs name are on this computer.
    pub path: PathBuf,
    pub line: Option<usize>,
    pub column: usize,
}

impl From<PathBuf> for ExternalPath {
    fn from(path: PathBuf) -> Self {
        Self { path, line: None, column: 0 }
    }
}

/// Where the paths come from, which decides what several of them open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// `CommandLineProcessor`: all of them.
    CommandLine,
    /// `ProjectUtil.openOrImportFilesAsync`: the first folder, or else the files.
    FileManager,
}

/// A project to open, or to bring to the front, with files in it.
#[derive(Debug, PartialEq)]
struct Step {
    root: MachinePathBuf,
    files: Vec<ExternalPath>,
}

/// The window of the project that was active last (`IdeFocusManager.getLastFocusedFrame`).
struct LastFocused(WindowId);

impl Global for LastFocused {}

/// Keeps the project that was active last in mind. Call once at startup.
pub(crate) fn init(cx: &mut App) {
    cx.observe_new(|_: &mut Workbench, window, cx| {
        let Some(window) = window else { return };
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                cx.set_global(LastFocused(window.window_handle().window_id()));
            }
        })
        .detach();
    })
    .detach();
}

/// What to open where, given the open projects and the folder of the scratch files.
fn plan(paths: Vec<ExternalPath>, open: &[MachinePathBuf], scratches: &MachinePath, origin: Origin) -> Vec<Step> {
    // `openOrImportFilesAsync` ends with the first project that it opens.
    if origin == Origin::FileManager
        && let Some(folder) = paths.iter().find(|path| path.path.is_dir())
    {
        return vec![Step { root: folder.path.clone().into(), files: Vec::new() }];
    }
    let mut steps: Vec<Step> = Vec::new();
    for path in paths {
        if path.path.is_dir() {
            if !steps.iter().any(|step| step.root == path.path) {
                steps.push(Step { root: path.path.into(), files: Vec::new() });
            }
            continue;
        }
        // Those that are about to open count as open. A worktree can be in the folder of its repository, and has its files.
        let known = steps.iter().map(|step| step.root.as_path()).chain(open.iter().map(MachinePathBuf::as_path));
        let containing = known.filter(|root| MachinePath::new(&path.path).starts_with(root)).max_by_key(|root| root.components().count());
        let root = containing.unwrap_or(scratches).to_owned();
        match steps.iter_mut().find(|step| step.root == root) {
            Some(step) => step.files.push(path),
            None => steps.push(Step { root, files: vec![path] }),
        }
    }
    steps
}

/// Opens `paths`, which are absolute, and brings the project of the last one to the front; with `focus` it becomes the active
/// window. Fails with a text for the user if one of the paths isn't there, once the others are open.
pub fn open_external(paths: Vec<ExternalPath>, origin: Origin, focus: bool, cx: &mut App) -> Result<(), String> {
    let (paths, missing): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.path.exists());
    let paths = paths.into_iter().map(|path| ExternalPath { path: dunce::canonicalize(&path.path).unwrap_or(path.path), ..path });
    let open = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
    let mut open: Vec<MachinePathBuf> = open.into_iter().map(|project| project.root).collect();
    if open.is_empty() {
        open = crate::projects_window::restored(cx);
    }

    let paths: Vec<_> = paths.collect();
    // Without a folder for the settings there are no scratch files.
    let folder = || paths.iter().find_map(|path| path.path.parent()).map(MachinePathBuf::from).unwrap_or_default();
    let scratches = crate::scratches::place().unwrap_or_else(folder);
    let steps = plan(paths, &open, &scratches, origin);
    let count = steps.len();
    for (index, Step { root, files }) in steps.into_iter().enumerate() {
        let is_last = index + 1 == count;
        let open_files = move |workbench: &mut Workbench, window: &mut gpui::Window, cx: &mut gpui::Context<Workbench>| {
            for file in files {
                workbench.open_file_at(file.path.into(), file.line.and_then(|line| line.checked_sub(1)), file.column, window, cx);
            }
        };
        match crate::projects_window::window_of(&root, cx) {
            Some(window) => {
                let shown = window.update(cx, |this, window, cx| {
                    let showing = if is_last { Showing::InFront } else { Showing::Behind };
                    let workbench = this.open(root.clone(), showing, window, cx);
                    this.run(&workbench, window, cx, open_files);
                    if is_last && focus {
                        window.activate_window();
                    }
                });
                if let Err(error) = shown {
                    log::error!("cannot show the project at {}: {error}", root.display());
                }
            }
            None => {
                let showing = match (is_last, focus) {
                    (true, true) => Showing::Active,
                    (true, false) => Showing::InFront,
                    (false, _) => Showing::Behind,
                };
                crate::open_project(root, showing, open_files, cx)
            }
        }
    }
    match missing.last() {
        Some(missing) => Err(message("dialog.message.can.not.open.file", &[&missing.path.display().to_string()], cx)),
        None => Ok(()),
    }
}

/// The window of the project that was active last (`CommandLineProcessor.findVisibleFrame`), or the one without a project.
fn last_window(cx: &App) -> Option<gpui::AnyWindowHandle> {
    let last = cx.try_global::<LastFocused>().map(|last| last.0);
    let windows = crate::project_windows(cx);
    let window = windows.iter().find(|window| Some(window.window_id()) == last).or(windows.last()).copied();
    window.or_else(|| crate::ProjectsWindow::find(cx).map(Into::into))
}

/// Brings the window that was active last to the front. Whether there is one.
pub fn show_last_project(cx: &mut App) -> bool {
    last_window(cx).is_some_and(|window| window.update(cx, |_, window, _| window.activate_window()).is_ok())
}

/// `CommandLineProcessorResult.showError`.
pub fn show_error(error: String, cx: &mut App) {
    let options = AlertOptions {
        title: message("dialog.title.cannot.execute.command", &[], cx).into(),
        message: error.into(),
        options: vec!["OK".into()],
        default: 0,
        icon: AlertIcon::Error,
        do_not_ask: None,
        help: None,
    };
    let bounds = last_window(cx).and_then(|window| window.update(cx, |_, window, _| window.bounds()).ok());
    AlertDialog::show_over(options, bounds, |_, _, _| {}, cx);
}

fn message(key: &str, arguments: &[&str], cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", key, arguments, cx).unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(root: &MachinePath, files: &[&MachinePath]) -> Step {
        Step { root: root.to_owned(), files: files.iter().map(|file| file.as_local().unwrap().to_path_buf().into()).collect() }
    }

    #[test]
    fn a_file_opens_in_the_best_project() {
        let folder = MachinePathBuf::from(std::env::temp_dir().join(format!("jolt-external-files-{}", std::process::id())));
        let [one, two, inner] = ["one", "two", "one/inner"].map(|name| folder.join(name));
        std::fs::create_dir_all(&inner.as_local().unwrap()).unwrap();
        std::fs::create_dir_all(two.join("src").as_local().unwrap()).unwrap();
        let [in_one, in_two] = [inner.join("a.txt"), two.join("src/b.txt")];
        let paths = |paths: &[&MachinePath]| {
            paths.iter().map(|path| ExternalPath::from(path.as_local().unwrap().to_path_buf())).collect::<Vec<_>>()
        };
        let scratches = folder.join("scratches");
        let plan = |given: &[&MachinePath], open: &[MachinePathBuf], origin| plan(paths(given), open, &scratches, origin);

        // The open project that has it, the innermost of several, or else the scratch files.
        let open = [two.clone(), one.clone(), inner.clone()];
        for origin in [Origin::CommandLine, Origin::FileManager] {
            assert_eq!(plan(&[&in_one], &open[..2], origin), [step(&one, &[&in_one])]);
            assert_eq!(plan(&[&in_one], &open, origin), [step(&inner, &[&in_one])]);
            assert_eq!(plan(&[&in_one, &in_two], &open[..1], origin), [step(&scratches, &[&in_one]), step(&two, &[&in_two])]);
            assert_eq!(plan(&[&in_two], &[], origin), [step(&scratches, &[&in_two])]);
        }
        // A folder is a project, and the files after it open in it.
        assert_eq!(plan(&[&one, &in_one], &[], Origin::CommandLine), [step(&one, &[&in_one])]);
        assert_eq!(plan(&[&one, &two, &one, &in_one], &[], Origin::CommandLine), [step(&one, &[&in_one]), step(&two, &[])]);
        assert_eq!(plan(&[&in_one, &two, &one], &[], Origin::FileManager), [step(&two, &[])]);
        std::fs::remove_dir_all(folder.as_local().unwrap()).unwrap();
    }
}
