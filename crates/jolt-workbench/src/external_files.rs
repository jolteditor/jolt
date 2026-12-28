// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/CommandLineProcessor.kt
// - platform/platform-impl/src/com/intellij/ide/CommandLineProcessorResult.kt
// - platform/platform-impl/src/com/intellij/ide/impl/ProjectUtil.kt (`openOrImportFilesAsync`)
// - platform/platform-impl/src/com/intellij/platform/PlatformProjectOpenProcessor.kt

//! Opens the folders and files that come from outside Jolt: the command line, another start of the program, or the system's
//! file manager.

use std::path::{Path, PathBuf};

use gpui::{App, Global, WindowId};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};

use crate::{OpenProjects, Showing, Workbench};

/// A folder or file to open. In a file the caret goes to `line`, which starts at 1, and `column`, which starts at 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalPath {
    pub path: PathBuf,
    pub line: Option<usize>,
    pub column: usize,
}

impl From<PathBuf> for ExternalPath {
    fn from(path: PathBuf) -> Self {
        Self { path, line: None, column: 0 }
    }
}

/// Where the paths come from, which decides the project that a file opens in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// `CommandLineProcessor`: the project that has the file, or else the one last used.
    CommandLine,
    /// `ProjectUtil.openOrImportFilesAsync`: the project last used.
    FileManager,
}

/// A project to open, or to bring to the front, with files in it.
#[derive(Debug, PartialEq)]
struct Step {
    root: PathBuf,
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

/// `PlatformProjectOpenProcessor.doOpenProject`: the project of a file that is in none of the open ones is the nearest folder
/// above it that was one before, or the folder it is in.
fn project_of(file: &Path) -> PathBuf {
    let folder = file.parent().unwrap_or(file);
    folder.ancestors().find(|folder| folder.join(".idea").is_dir()).unwrap_or(folder).to_owned()
}

/// What to open where, given the open projects, the one last used being the first.
fn plan(paths: Vec<ExternalPath>, open: &[PathBuf], origin: Origin) -> Vec<Step> {
    // `openOrImportFilesAsync` ends with the first project that it opens.
    if origin == Origin::FileManager
        && let Some(folder) = paths.iter().find(|path| path.path.is_dir())
    {
        return vec![Step { root: folder.path.clone(), files: Vec::new() }];
    }
    let mut steps: Vec<Step> = Vec::new();
    for path in paths {
        if path.path.is_dir() {
            if !steps.iter().any(|step| step.root == path.path) {
                steps.push(Step { root: path.path, files: Vec::new() });
            }
            continue;
        }
        // Those that are about to open count as open, the newest as the one last used.
        let known = || steps.iter().rev().map(|step| &step.root).chain(open);
        // `findBestProject`.
        let containing = known().find(|root| origin == Origin::CommandLine && path.path.starts_with(root));
        let root = containing.or_else(|| known().next()).cloned().unwrap_or_else(|| project_of(&path.path));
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
    let last = cx.try_global::<LastFocused>().map(|last| last.0);
    let mut open = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
    open.sort_by_key(|project| (Some(project.window) != last, !project.in_front, project.is_waiting));
    let mut open: Vec<PathBuf> = open.into_iter().map(|project| project.root).collect();
    if open.is_empty() {
        open = crate::projects_window::restored(cx);
    }

    let steps = plan(paths.collect(), &open, origin);
    let count = steps.len();
    for (index, Step { root, files }) in steps.into_iter().enumerate() {
        let is_last = index + 1 == count;
        let open_files = move |workbench: &mut Workbench, window: &mut gpui::Window, cx: &mut gpui::Context<Workbench>| {
            for file in files {
                workbench.open_file_at(file.path, file.line.and_then(|line| line.checked_sub(1)), file.column, window, cx);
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

    fn step(root: &Path, files: &[&Path]) -> Step {
        Step { root: root.to_owned(), files: files.iter().map(|file| file.to_path_buf().into()).collect() }
    }

    #[test]
    fn a_file_opens_in_the_best_project() {
        let folder = std::env::temp_dir().join(format!("jolt-external-files-{}", std::process::id()));
        let [one, two, inner] = ["one", "two", "one/inner"].map(|name| folder.join(name));
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::create_dir_all(two.join("src")).unwrap();
        std::fs::create_dir_all(two.join(".idea")).unwrap();
        let [in_one, in_two] = [inner.join("a.txt"), two.join("src/b.txt")];
        let paths = |paths: &[&Path]| paths.iter().map(|path| ExternalPath::from(path.to_path_buf())).collect::<Vec<_>>();
        let plan = |given: &[&Path], open: &[PathBuf], origin| plan(paths(given), open, origin);

        // Without an open project: where there was one before, or else the file's folder.
        assert_eq!(plan(&[&in_two], &[], Origin::CommandLine), [step(&two, &[&in_two])]);
        assert_eq!(plan(&[&in_one], &[], Origin::CommandLine), [step(&inner, &[&in_one])]);
        // The open project that has it, or the one last used.
        let open = [two.clone(), one.clone()];
        assert_eq!(plan(&[&in_one], &open, Origin::CommandLine), [step(&one, &[&in_one])]);
        assert_eq!(plan(&[&in_one], &open[..1], Origin::CommandLine), [step(&two, &[&in_one])]);
        assert_eq!(plan(&[&in_one], &open, Origin::FileManager), [step(&two, &[&in_one])]);
        // A folder is a project, and the files after it open in it.
        assert_eq!(plan(&[&one, &in_one], &[], Origin::CommandLine), [step(&one, &[&in_one])]);
        assert_eq!(plan(&[&one, &two, &one, &in_one], &[], Origin::CommandLine), [step(&one, &[&in_one]), step(&two, &[])]);
        assert_eq!(plan(&[&in_one, &two, &one], &[], Origin::FileManager), [step(&two, &[])]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
