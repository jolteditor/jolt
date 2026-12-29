// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/workingTrees/GitCreateWorkingTreeService.kt
// - plugins/git4idea/backend/src/workingTrees/GitWorktreeNotifications.kt
// - plugins/git4idea/backend/src/branch/GitCheckoutInOtherWorktreeDialogs.kt

//! Making worktrees of a repository, whose project may be closed: what the dialog asks for, `git worktree add` in the background, and
//! the project in the new folder opened.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, Window};
use jolt_git::{Error, Progress, RefKind, Repository, WorktreeFailure};
use jolt_settings::{ProjectProperties, trusted_projects};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};

use crate::new_worktree_dialog::{Chosen, NewWorktreeDialog};
use crate::open_projects::OpenProjects;
use crate::project_widget::path_to_display;
use crate::projects_window::{self, ProjectsWindow};
use crate::workbench::{Workbench, notify_error_with_details};

/// `LAST_PARENT_PATH_KEY`: the folder that the project's last worktree was put into.
const LAST_LOCATION: &str = "Git.CreateWorkingTree.LastParentPath";
/// `JBUI.DialogSizes.medium`.
const DIALOG_WIDTH: f32 = 500.;
/// `GitNotificationIdsHolder.WORKTREE_ADD_FAILED`.
const ADD_FAILED: &str = "git.worktree.add.failed";
const ADD_FAILED_TITLE: &str = "Worktree creation failed";

/// The repository that worktrees can be made of for the project in `root`: git may run in it, and it has a commit
/// (`GitCreateWorkingTreeAction.update`).
pub(crate) fn repository_of(root: &Path) -> Option<Repository> {
    Repository::discover(root).filter(|repository| repository.head().is_some())
}

/// `collectDataAndCreateWorkingTree`: asks for the worktree that is to be made of the repository of the project in `root`, from the
/// branch or tag `from` if there is one, makes it and opens it.
pub(crate) fn new_worktree(root: PathBuf, from: Option<(RefKind, String)>, cx: &mut App) {
    projects_window::with_window(cx, move |_, window, cx| {
        if !jolt_ui::dialog::has_modal(cx) {
            show_dialog(root, from, window, cx);
        }
    });
}

fn show_dialog(root: PathBuf, from: Option<(RefKind, String)>, window: &mut Window, cx: &mut App) {
    let Some(repository) = repository_of(&root) else { return };
    let location = usual_location(&root, &repository);
    let content = cx.new(|cx| NewWorktreeDialog::new(&repository, from.as_ref(), &location.display().to_string(), window, cx));
    let (preferred, least) = content.update(cx, |dialog, cx| {
        let preferred = dialog.preferred_size(DIALOG_WIDTH - 2. * INSET_X, window, cx);
        (preferred, gpui::size(dialog.least_width(window, cx), preferred.height))
    });
    let (enabled, applied, result) = (content.downgrade(), content.clone(), content.clone());
    let options = DialogOptions {
        content_min_size: Some(least),
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default("Create and Open Worktree")
                .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).is_ok_enabled(cx))),
        ],
        help: Some("worktree-help"),
        before_close: Some(Rc::new(move |closed, window, cx| {
            closed != DialogResult::Button(1) || applied.update(cx, |dialog, cx| dialog.apply(window, cx))
        })),
        place: Some(jolt_settings::window_state::dialog_place(&root, "Git.CreateWorkingTreeDialog", window, cx)),
        ..DialogOptions::new("New Worktree", content, preferred)
    };
    let answered = move |closed: DialogResult, cx: &mut App| {
        let chosen = (closed == DialogResult::Button(1)).then(|| result.read(cx).chosen(cx)).flatten();
        let Some(chosen) = chosen else { return };
        ProjectProperties::set(&root, LAST_LOCATION, chosen.location.as_str().into());
        create(root, repository, chosen, false, cx);
    };
    DialogWrapper::open(options, window, answered, cx);
}

/// Where the last worktree was put, or else beside the project (`computeInitialParentPath`).
fn usual_location(root: &Path, repository: &Repository) -> PathBuf {
    if let Some(last) = ProjectProperties::get(root, LAST_LOCATION).as_ref().and_then(|last| last.as_str()) {
        return PathBuf::from(last);
    }
    let above = repository.root().ancestors().skip(1).find(|folder| !folder.starts_with(root));
    above.map_or_else(|| std::env::home_dir().unwrap_or_default().join("Projects"), Path::to_owned)
}

/// Who shows what goes on in the project in `root`: itself, or if it is closed, the one in front.
fn shown_in(root: &Path, cx: &App) -> Option<Entity<Workbench>> {
    let own = OpenProjects::at(root, cx).and_then(|project| project.workbench.upgrade());
    own.or_else(|| ProjectsWindow::find(cx)?.read(cx).ok()?.front())
}

/// `doCreateWorkingTree`.
fn create(root: PathBuf, repository: Repository, chosen: Chosen, force: bool, cx: &mut App) {
    let progress = Progress::default();
    let process = shown_in(&root, cx).map(|workbench| {
        let (processes, progress) = (workbench.read(cx).processes.clone(), progress.clone());
        let cancel: Rc<dyn Fn(&mut App)> = Rc::new(move |_| progress.cancel());
        // GitBundle `progress.title.creating.worktree`.
        let id = processes.update(cx, |processes, cx| processes.start("Creating worktree", Some(cancel), Default::default(), cx));
        (processes, id)
    });
    let run = {
        let (repository, new) = (repository.clone(), chosen.worktree.clone());
        cx.background_spawn(async move {
            let made = repository.add_worktree(&new, force, &progress);
            (made, dunce::canonicalize(&new.folder).unwrap_or(new.folder))
        })
    };
    cx.spawn(async move |cx| {
        let (made, folder) = run.await;
        cx.update(|cx| {
            if let Some((processes, id)) = process {
                processes.update(cx, |processes, cx| processes.finish(id, cx));
            }
            // The list of projects reads the repository's files again.
            cx.default_global::<crate::WorktreesChanged>();
            match made {
                None => {}
                Some(Ok(())) => {
                    trusted_projects::worktree_made(&folder, chosen.is_own, cx);
                    crate::open_or_activate(folder, cx);
                }
                Some(Err(WorktreeFailure::InUse { branch, folder, error })) if !force => {
                    ask_to_share(root, repository, chosen, (&branch, &folder), error, cx);
                }
                Some(Err(WorktreeFailure::InUse { error, .. } | WorktreeFailure::Other(error))) => failed(&root, &error, cx),
            }
        });
    })
    .detach();
}

/// `confirmCreateWorktreeIgnoringOtherWorktree`: another worktree has the branch, which git only gives to a second one when it is told.
fn ask_to_share(root: PathBuf, repository: Repository, chosen: Chosen, (branch, folder): (&str, &Path), error: Error, cx: &mut App) {
    let message = format!("Branch '{branch}' is already checked out in a worktree at:\n{}", path_to_display(folder));
    projects_window::with_window(cx, move |_, window, cx| {
        let options = AlertOptions {
            title: "Worktree Conflict".into(),
            message: message.into(),
            options: vec!["Create Anyway".into(), "&Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let answered = move |choice: Option<usize>, cx: &mut App| match choice {
            Some(0) => create(root, repository, chosen, true, cx),
            // `createGitWorkingTree` tells of what git said then too.
            _ => failed(&root, &error, cx),
        };
        AlertDialog::show(options, window, answered, cx);
    });
}

/// `notifyWorktreeAddFailed`, in a dialog when no project is open that could show a notification.
fn failed(root: &Path, error: &Error, cx: &mut App) {
    let message = error.presentable();
    if let Some(workbench) = shown_in(root, cx) {
        return notify_error_with_details(&workbench.downgrade(), ADD_FAILED, ADD_FAILED_TITLE, &message, cx);
    }
    projects_window::with_window(cx, move |_, window, cx| {
        let options = AlertOptions {
            title: ADD_FAILED_TITLE.into(),
            message: message.into(),
            options: vec!["OK".into()],
            default: 0,
            icon: AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        AlertDialog::show(options, window, |_, _| {}, cx);
    });
}
