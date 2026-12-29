// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/workingTrees/GitCreateWorkingTreeService.kt
// - plugins/git4idea/backend/src/workingTrees/GitWorkingTreesService.kt
// - plugins/git4idea/backend/src/workingTrees/GitWorktreeNotifications.kt
// - plugins/git4idea/backend/src/workingTrees/ui/actions/RemoveWorkingTreeAction.kt
// - plugins/git4idea/backend/src/branch/GitCheckoutInOtherWorktreeDialogs.kt

//! Making and deleting worktrees of a repository, whose project may be closed: what the dialog asks for, `git worktree` in the
//! background, and the project in the folder opened or closed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, Global, Window};
use jolt_git::{Error, OnlyThere, Progress, RefKind, Repository, WorktreeFailure};
use jolt_settings::{ProjectProperties, trusted_projects};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};

use crate::branch_actions::{self, BranchAction};
use crate::main_menu::message;
use crate::new_worktree_dialog::{Chosen, NewWorktreeDialog};
use crate::open_projects::OpenProjects;
use crate::project_widget::path_to_display;
use crate::projects_window::{self, ProjectsWindow};
use crate::workbench::{Workbench, notify_error_with_details, notify_success};

/// `LAST_PARENT_PATH_KEY`: the folder that the project's last worktree was put into.
const LAST_LOCATION: &str = "Git.CreateWorkingTree.LastParentPath";
/// `JBUI.DialogSizes.medium`.
const DIALOG_WIDTH: f32 = 500.;
/// `GitNotificationIdsHolder.WORKTREE_ADD_FAILED`.
const ADD_FAILED: &str = "git.worktree.add.failed";
/// `GitNotificationIdsHolder.WORKING_TREE_COULD_NOT_DELETE`.
const DELETE_FAILED: &str = "git.working.tree.not.deleted";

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

/// `GitCheckoutInOtherWorktreeDialogs.buildAndShow`: the worktree in `folder` has `branch` checked out.
pub(crate) fn conflict(branch: &str, folder: &Path, buttons: &[&'static str]) -> AlertOptions {
    AlertOptions {
        title: "Worktree Conflict".into(),
        message: format!("Branch '{branch}' is already checked out in a worktree at:\n{}", path_to_display(folder)).into(),
        options: buttons.iter().map(|text| (*text).into()).collect(),
        default: 0,
        icon: AlertIcon::Question,
        do_not_ask: None,
        help: None,
    }
}

/// `confirmCreateWorktreeIgnoringOtherWorktree`: another worktree has the branch, which git only gives to a second one when it is told.
fn ask_to_share(root: PathBuf, repository: Repository, chosen: Chosen, (branch, folder): (&str, &Path), error: Error, cx: &mut App) {
    let options = conflict(branch, folder, &["Create Anyway", "&Cancel"]);
    projects_window::with_window(cx, move |_, window, cx| {
        let answered = move |choice: Option<usize>, cx: &mut App| match choice {
            Some(0) => create(root, repository, chosen, true, cx),
            // `createGitWorkingTree` tells of what git said then too.
            _ => failed(&root, &error, cx),
        };
        AlertDialog::show(options, window, answered, cx);
    });
}

/// The worktrees that are being deleted (`rootsUnderDeletion`).
#[derive(Default)]
struct Deleting(HashSet<PathBuf>);

impl Global for Deleting {}

/// Asks whether to delete the worktree in `folder` of the repository in `main`, and deletes it. The dialog is Jolt's own: it says what
/// is lost, and that an open project closes, for which IntelliJ asks another question (`shouldStopDeletion`).
pub(crate) fn delete_worktree(main: PathBuf, folder: PathBuf, cx: &mut App) {
    let Some(repository) = Repository::discover(&main) else { return };
    if cx.default_global::<Deleting>().0.contains(&folder) {
        return;
    }
    let is_open = OpenProjects::at(&folder, cx).is_some();
    if is_open {
        // What isn't saved is lost too, and is counted then.
        crate::workbench::save_all(cx);
    }
    let read = {
        let (repository, folder, is_trusted) = (repository.clone(), folder.clone(), trusted_projects::is_trusted(&folder));
        cx.background_spawn(async move {
            let worktrees = repository.worktrees();
            let worktree = worktrees.iter().find(|worktree| worktree.path == folder && !worktree.is_main)?;
            let is_shared = |branch: &str| worktrees.iter().filter(|other| other.branch.as_deref() == Some(branch)).count() > 1;
            let branch =
                worktree.branch.clone().filter(|branch| !is_shared(branch) && repository.default_branch().as_ref() != Some(branch));
            // Git takes those in its folder along.
            let inside = worktrees.iter().filter(|other| other.path != folder && other.path.starts_with(&folder)).count();
            Some((repository.only_in_worktree(worktree, is_trusted), inside, branch, worktree.branch.is_none()))
        })
    };
    cx.spawn(async move |cx| {
        let Some((only, inside, branch, is_detached)) = read.await else { return };
        cx.update(|cx| {
            let protected = crate::update_process::git_options(cx).protected_branches;
            let branch = branch.filter(|branch| !crate::push_dialog::is_branch_protected(branch, &protected));
            let options = AlertOptions {
                title: "Delete Worktree".into(),
                message: question(&folder, only, inside, is_detached, is_open).into(),
                options: vec!["Delete Worktree".into(), "&Cancel".into()],
                default: 0,
                icon: AlertIcon::Question,
                do_not_ask: branch.as_ref().map(|branch| match only.commits {
                    0 => format!("Also delete branch \u{2018}{branch}\u{2019}").into(),
                    count => format!("Also delete branch \u{2018}{branch}\u{2019} with {}", counted(count, "unpushed commit")).into(),
                }),
                help: None,
            };
            let answered = move |choice: Option<usize>, with_branch: bool, cx: &mut App| {
                if choice == Some(0) {
                    close_and_delete(main, repository, folder, branch.filter(|_| with_branch), cx);
                }
            };
            projects_window::with_window(cx, move |_, window, cx| {
                if !jolt_ui::dialog::has_modal(cx) {
                    AlertDialog::show_checked(options, window, answered, cx);
                }
            });
        });
    })
    .detach();
}

pub(crate) fn counted(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// What is asked, and what goes with the folder. Commits go with it only if no branch has them.
fn question(folder: &Path, only: OnlyThere, inside: usize, is_detached: bool, is_open: bool) -> String {
    let mut lost = Vec::new();
    if only.files > 0 {
        lost.push(counted(only.files, "changed file"));
    }
    if is_detached && only.commits > 0 {
        lost.push(format!("{} without a branch", counted(only.commits, "commit")));
    }
    if inside > 0 {
        lost.push(format!("{} in this folder", counted(inside, "other worktree")));
    }
    let mut text = format!("Delete worktree at {}?", path_to_display(folder));
    if !lost.is_empty() {
        text.push_str(&format!("\n{} will be lost.", crate::git_operations::join_with_and(&lost, 0)));
    }
    if is_open {
        text.push_str("\nThe project will be closed.");
    }
    text
}

#[cfg(test)]
#[test]
fn what_the_question_says() {
    let folder = Path::new("/work/app-side");
    let ask = |files, commits, inside, is_detached, is_open| {
        question(folder, OnlyThere { files, commits }, inside, is_detached, is_open).replace("Delete worktree at /work/app-side?", "")
    };
    assert_eq!(ask(0, 2, 0, false, false), "");
    assert_eq!(ask(1, 0, 0, false, true), "\n1 changed file will be lost.\nThe project will be closed.");
    assert_eq!(ask(3, 1, 0, true, false), "\n3 changed files and 1 commit without a branch will be lost.");
    assert_eq!(
        ask(3, 2, 1, true, false),
        "\n3 changed files, 2 commits without a branch and 1 other worktree in this folder will be lost."
    );
}

/// `doDeleteWorkingTree`: closes the projects in the folder, the repository's own coming to the front for one that was there, and then
/// deletes it, unless one of them has files that can't be saved.
fn close_and_delete(main: PathBuf, repository: Repository, folder: PathBuf, branch: Option<String>, cx: &mut App) {
    let roots = cx.default_global::<OpenProjects>().0.iter().map(|project| project.root.clone());
    let open: Vec<PathBuf> = roots.filter(|root| root.starts_with(&folder) && !main.starts_with(root)).collect();
    let is_in_front = |root: &PathBuf| OpenProjects::at(root, cx).is_some_and(|project| project.in_front);
    if open.iter().any(is_in_front) && OpenProjects::at(&main, cx).is_some() {
        crate::open_or_activate(main.clone(), cx);
    }
    projects_window::with_window(cx, move |this, window, cx| {
        if open.iter().all(|root| this.close(root, window, cx)) {
            cx.defer(move |cx| delete(main, repository, folder, branch, false, cx));
        }
    });
}

/// `git worktree remove` in the background. `by_hand` deletes the folder itself first (`retryDeletionOnWindows`).
fn delete(main: PathBuf, repository: Repository, folder: PathBuf, branch: Option<String>, by_hand: bool, cx: &mut App) {
    if !cx.default_global::<Deleting>().0.insert(folder.clone()) {
        return;
    }
    let process = shown_in(&main, cx).map(|workbench| {
        let processes = workbench.read(cx).processes.clone();
        // GitBundle `progress.title.deleting.worktree`.
        let id = processes.update(cx, |processes, cx| processes.start("Deleting worktree\u{2026}", None, Default::default(), cx));
        (processes, id)
    });
    let run = {
        let (repository, folder) = (repository.clone(), folder.clone());
        cx.background_spawn(async move {
            if by_hand && folder.exists() {
                std::fs::remove_dir_all(&folder).map_err(|error| Error(error.to_string()))?;
            }
            repository.remove_worktree(&folder)
        })
    };
    cx.spawn(async move |cx| {
        let deleted = run.await;
        cx.update(|cx| {
            if let Some((processes, id)) = process {
                processes.update(cx, |processes, cx| processes.finish(id, cx));
            }
            cx.default_global::<Deleting>().0.remove(&folder);
            match deleted {
                Ok(()) => tell_deleted(&main, repository, &folder, branch, cx),
                // `isPermissionDenied`: a program that had the folder open may just be ending.
                Err(error) if cfg!(windows) && !by_hand && error.0.to_lowercase().contains("permission denied") => {
                    ask_to_try_again(main, repository, folder, branch, cx);
                }
                Err(error) => deletion_failed(&main, &error, cx),
            }
            cx.default_global::<crate::WorktreesChanged>();
        });
    })
    .detach();
}

/// Nothing is known any more of the worktree that was in `folder`.
pub(crate) fn forget_deleted(folder: &Path, cx: &mut App) {
    // Another worktree in that place is another one.
    trusted_projects::worktree_made(folder, false, cx);
    let recent = jolt_settings::recent_projects::recent_projects();
    for project in recent.iter().filter(|project| project.path.starts_with(folder)) {
        jolt_settings::recent_projects::remove(&project.path);
    }
    crate::forget_project(folder, cx);
}

/// `onWorkingTreeDeleted` and `notifyWorkingTreesDeletedSuccess`, and the branch deleted, which can be restored.
fn tell_deleted(main: &Path, repository: Repository, folder: &Path, branch: Option<String>, cx: &mut App) {
    forget_deleted(folder, cx);
    let Some(workbench) = shown_in(main, cx) else { return };
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let text = format!("Deleted worktree `{}`", jolt_ui::notification_balloon::escape_html(&name));
    notify_success(&workbench.downgrade(), "git.working.tree.deleted", "", &text, cx);
    if let (Some(branch), Some(window)) = (branch, ProjectsWindow::find(cx)) {
        branch_actions::run(repository, BranchAction::Delete(branch), window.into(), workbench.downgrade(), cx);
    }
}

/// `retryDeletionOnWindows`.
fn ask_to_try_again(main: PathBuf, repository: Repository, folder: PathBuf, branch: Option<String>, cx: &mut App) {
    // GitBundle `Git.WorkingTrees.dialog.inuse.message`.
    let message = message("messages.GitBundle", "Git.WorkingTrees.dialog.inuse.message", &[&path_to_display(&folder)], cx);
    projects_window::with_window(cx, move |_, window, cx| {
        let options = AlertOptions {
            title: "Worktree Deletion Failed".into(),
            message: message.into(),
            options: vec!["Try Again".into(), "&Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let answered = move |choice: Option<usize>, cx: &mut App| {
            if choice == Some(0) {
                delete(main, repository, folder, branch, true, cx);
            }
        };
        AlertDialog::show(options, window, answered, cx);
    });
}

/// `notifyWorktreeAddFailed`.
fn failed(root: &Path, error: &Error, cx: &mut App) {
    tell_error(root, ADD_FAILED, "Worktree creation failed", error, cx);
}

/// `notifyWorkingTreesDeletedError`.
pub(crate) fn deletion_failed(root: &Path, error: &Error, cx: &mut App) {
    tell_error(root, DELETE_FAILED, "Worktree deletion failed", error, cx);
}

/// Whether the worktree in `folder` is being deleted.
pub(crate) fn is_deleting(folder: &Path, cx: &App) -> bool {
    cx.try_global::<Deleting>().is_some_and(|deleting| deleting.0.contains(folder))
}

/// An error of git's, in a dialog when no project is open that could show a notification.
fn tell_error(root: &Path, id: &str, title: &'static str, error: &Error, cx: &mut App) {
    let message = error.presentable();
    if let Some(workbench) = shown_in(root, cx) {
        return notify_error_with_details(&workbench.downgrade(), id, title, &message, cx);
    }
    projects_window::with_window(cx, move |_, window, cx| {
        let options = AlertOptions {
            title: title.into(),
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
