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
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Global, Window};
use jolt_git::{Error, Progress, RefKind};
use jolt_protocol::ReadGitOrigin;
use jolt_protocol::{
    AddGitWorktree, AddedGitWorktree, DeleteGitWorktree, GitBranchInUse, GitRefs, GitRepository, GitWorktreeLoss, ReadGitRefs,
    ReadGitWorktreeLoss,
};
use jolt_settings::{ProjectProperties, trusted_projects};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::branch_actions::{self, BranchAction};
use crate::main_menu::message;
use crate::new_worktree_dialog::{Chosen, NewWorktreeDialog};
use crate::open_projects::OpenProjects;
use crate::project_widget::path_to_display;
use crate::projects_window::{self, ProjectsWindow};
use crate::workbench::{Workbench, notify_error_with_details, notify_success};
use crate::workers;

/// `LAST_PARENT_PATH_KEY`: the folder that the project's last worktree was put into.
const LAST_LOCATION: &str = "Git.CreateWorkingTree.LastParentPath";
/// `JBUI.DialogSizes.medium`.
const DIALOG_WIDTH: f32 = 500.;
/// `GitNotificationIdsHolder.WORKTREE_ADD_FAILED`.
const ADD_FAILED: &str = "git.worktree.add.failed";
/// `GitNotificationIdsHolder.WORKING_TREE_COULD_NOT_DELETE`.
const DELETE_FAILED: &str = "git.working.tree.not.deleted";

/// `collectDataAndCreateWorkingTree`: asks for the worktree that is to be made of the repository of the project in `root`, from the
/// branch or tag `from` if there is one, makes it and opens it.
pub(crate) fn new_worktree(root: MachinePathBuf, from: Option<(RefKind, String)>, cx: &mut App) {
    let repository = workers::repository(&root, false, cx);
    let refs = workers::ask(&root, |folder| ReadGitRefs { folder }, cx);
    cx.spawn(async move |cx| {
        // There are no branches if git may not run (`GitCreateWorkingTreeAction.update`).
        let (Some(repository), Some(Some(refs))) = futures::join!(repository, refs) else { return };
        // A worktree starts from a commit.
        if refs.head.is_none() {
            return;
        }
        cx.update(|cx| {
            projects_window::with_window(cx, move |_, window, cx| {
                if !jolt_ui::dialog::has_modal(cx) {
                    show_dialog(root, repository, refs, from, window, cx);
                }
            });
        });
    })
    .detach();
}

fn show_dialog(
    root: MachinePathBuf,
    repository: GitRepository,
    refs: GitRefs,
    from: Option<(RefKind, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let location = usual_location(&root, &root.machine().path(&repository.root));
    let content =
        cx.new(|cx| NewWorktreeDialog::new(root.machine(), &repository, refs, from.as_ref(), &location.display().to_string(), window, cx));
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
        create(root, chosen, false, cx);
    };
    DialogWrapper::open(options, window, answered, cx);
}

/// Where the last worktree was put, or else beside the project (`computeInitialParentPath`).
fn usual_location(root: &MachinePath, repository: &MachinePath) -> MachinePathBuf {
    if let Some(last) = ProjectProperties::get(root, LAST_LOCATION).as_ref().and_then(|last| last.as_str()) {
        return root.on_same_machine(last);
    }
    let above = repository.ancestors().skip(1).find(|folder| !folder.starts_with(root));
    above.map_or_else(|| jolt_util::home::on(&root.machine()).unwrap_or_default().join("Projects"), MachinePath::to_owned)
}

/// Who shows what goes on in the project in `root`: itself, or if it is closed, the one in front.
fn shown_in(root: &MachinePath, cx: &App) -> Option<Entity<Workbench>> {
    let own = OpenProjects::at(root, cx).and_then(|project| project.workbench.upgrade());
    own.or_else(|| ProjectsWindow::find(cx)?.read(cx).ok()?.front())
}

/// `doCreateWorkingTree`.
fn create(root: MachinePathBuf, chosen: Chosen, shares_branch: bool, cx: &mut App) {
    let progress = Progress::default();
    let process = shown_in(&root, cx).map(|workbench| {
        let (processes, progress) = (workbench.read(cx).processes.clone(), progress.clone());
        let cancel: Rc<dyn Fn(&mut App)> = Rc::new(move |_| progress.cancel());
        // GitBundle `progress.title.creating.worktree`.
        let id = processes.update(cx, |processes, cx| processes.start("Creating worktree", Some(cancel), Default::default(), cx));
        (processes, id)
    });
    let Chosen { folder, from, branch, is_trusted, .. } = chosen.clone();
    let worktree = workers::folder(&folder);
    let add = |folder| AddGitWorktree { folder, worktree, from, branch, is_trusted, shares_branch };
    let added = workers::change(&root, add, &progress, cx);
    cx.spawn(async move |cx| {
        let added = added.await.unwrap_or_else(AddedGitWorktree::Failed);
        // What it is a worktree of, before it opens.
        let origin = match &added {
            AddedGitWorktree::Made(made) => {
                let folder = made.clone();
                cx.update(|cx| workers::ask_on(&root.machine(), ReadGitOrigin { folder }, cx)).await
            }
            _ => None,
        };
        cx.update(|cx| {
            if let Some((processes, id)) = process {
                processes.update(cx, |processes, cx| processes.finish(id, cx));
            }
            // The list of projects reads the repository's files again.
            cx.default_global::<crate::WorktreesChanged>();
            match added {
                AddedGitWorktree::Cancelled => {}
                AddedGitWorktree::Made(made) => {
                    let folder = root.machine().path(&made);
                    if let Some(origin) = origin {
                        OpenProjects::worktree_told(&folder, origin.worktree_of, cx);
                    }
                    trusted_projects::worktree_made(&folder, chosen.is_own, cx);
                    crate::open_or_activate(folder, cx);
                }
                AddedGitWorktree::InUse(in_use) if !shares_branch => ask_to_share(root, chosen, in_use, cx),
                AddedGitWorktree::InUse(GitBranchInUse { error, .. }) | AddedGitWorktree::Failed(error) => failed(&root, &error, cx),
            }
        });
    })
    .detach();
}

/// `GitCheckoutInOtherWorktreeDialogs.buildAndShow`: the worktree in `folder` has `branch` checked out.
pub(crate) fn conflict(branch: &str, folder: &MachinePath, buttons: &[&'static str]) -> AlertOptions {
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
fn ask_to_share(root: MachinePathBuf, chosen: Chosen, GitBranchInUse { branch, folder, error }: GitBranchInUse, cx: &mut App) {
    let options = conflict(&branch, &root.machine().path(&folder), &["Create Anyway", "&Cancel"]);
    projects_window::with_window(cx, move |_, window, cx| {
        let answered = move |choice: Option<usize>, cx: &mut App| match choice {
            Some(0) => create(root, chosen, true, cx),
            // `createGitWorkingTree` tells of what git said then too.
            _ => failed(&root, &error, cx),
        };
        AlertDialog::show(options, window, answered, cx);
    });
}

/// The worktrees that are being deleted (`rootsUnderDeletion`).
#[derive(Default)]
struct Deleting(HashSet<MachinePathBuf>);

impl Global for Deleting {}

/// Asks whether to delete the worktree in `folder` of the repository in `main`, and deletes it. The dialog is Jolt's own: it says what
/// is lost, and that an open project closes, for which IntelliJ asks another question (`shouldStopDeletion`).
pub(crate) fn delete_worktree(main: MachinePathBuf, folder: MachinePathBuf, cx: &mut App) {
    if !trusted_projects::is_trusted(&main) || is_deleting(&folder, cx) {
        return;
    }
    let is_open = OpenProjects::has(&folder, cx);
    if is_open {
        // What isn't saved is lost too, and is counted then.
        crate::workbench::save_all(cx, |_, _| {});
    }
    let worktree = workers::folder(&folder);
    let read = workers::ask(&main, |folder| ReadGitWorktreeLoss { folder, worktree }, cx);
    cx.spawn(async move |cx| {
        let Some(Some(loss)) = read.await else { return };
        cx.update(|cx| {
            let protected = crate::update_process::git_options(cx).protected_branches;
            let branch = loss.branch.clone().filter(|branch| !crate::push_dialog::is_branch_protected(branch, &protected));
            let options = AlertOptions {
                title: "Delete Worktree".into(),
                message: question(&folder, &loss, is_open).into(),
                options: vec!["Delete Worktree".into(), "&Cancel".into()],
                default: 0,
                icon: AlertIcon::Question,
                do_not_ask: branch.as_ref().map(|branch| match loss.commits {
                    0 => format!("Also delete branch \u{2018}{branch}\u{2019}").into(),
                    count => format!("Also delete branch \u{2018}{branch}\u{2019} with {}", counted(count, "unpushed commit")).into(),
                }),
                help: None,
            };
            let answered = move |choice: Option<usize>, with_branch: bool, cx: &mut App| {
                if choice == Some(0) {
                    close_and_delete(main, folder, branch.filter(|_| with_branch), cx);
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
fn question(folder: &MachinePath, loss: &GitWorktreeLoss, is_open: bool) -> String {
    let mut lost = Vec::new();
    if loss.files > 0 {
        lost.push(counted(loss.files, "changed file"));
    }
    if loss.is_detached && loss.commits > 0 {
        lost.push(format!("{} without a branch", counted(loss.commits, "commit")));
    }
    if loss.worktrees > 0 {
        lost.push(format!("{} in this folder", counted(loss.worktrees, "other worktree")));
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
    let folder = MachinePath::new("/work/app-side");
    let ask = |files, commits, worktrees, is_detached, is_open| {
        question(folder, &GitWorktreeLoss { files, commits, worktrees, is_detached, branch: None }, is_open)
            .replace("Delete worktree at /work/app-side?", "")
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
fn close_and_delete(main: MachinePathBuf, folder: MachinePathBuf, branch: Option<String>, cx: &mut App) {
    let roots = cx.default_global::<OpenProjects>().0.iter().map(|project| project.root.clone());
    let open: Vec<MachinePathBuf> = roots.filter(|root| root.starts_with(&folder) && !main.starts_with(root)).collect();
    let is_in_front = |root: &MachinePathBuf| OpenProjects::at(root, cx).is_some_and(|project| project.in_front);
    if open.iter().any(is_in_front) && OpenProjects::at(&main, cx).is_some() {
        crate::open_or_activate(main.clone(), cx);
    }
    projects_window::with_window(cx, move |this, window, cx| {
        close_each(open.into_iter(), this, window, cx, Box::new(move |cx| delete(main, folder, branch, false, cx)));
    });
}

/// Closes projects, up to one that can't be saved, which `then` doesn't follow.
fn close_each(
    mut roots: std::vec::IntoIter<MachinePathBuf>,
    projects: &mut ProjectsWindow,
    window: &mut Window,
    cx: &mut Context<ProjectsWindow>,
    then: Box<dyn FnOnce(&mut App)>,
) {
    let Some(root) = roots.next() else { return cx.defer(then) };
    projects.close(&root, crate::projects_window::Terminals::Ask, window, cx, |is_closed, projects, window, cx| {
        if is_closed {
            close_each(roots, projects, window, cx, then);
        }
    });
}

/// `git worktree remove` in the background. With `files_first` the folder itself is deleted before (`retryDeletionOnWindows`).
fn delete(main: MachinePathBuf, folder: MachinePathBuf, branch: Option<String>, files_first: bool, cx: &mut App) {
    if !cx.default_global::<Deleting>().0.insert(folder.clone()) {
        return;
    }
    let process = shown_in(&main, cx).map(|workbench| {
        let processes = workbench.read(cx).processes.clone();
        // GitBundle `progress.title.deleting.worktree`.
        let id = processes.update(cx, |processes, cx| processes.start("Deleting worktree\u{2026}", None, Default::default(), cx));
        (processes, id)
    });
    let worktree = workers::folder(&folder);
    let run = workers::change(&main, |folder| DeleteGitWorktree { folder, worktree, files_first }, &Progress::default(), cx);
    cx.spawn(async move |cx| {
        let deleted = run.await.flatten();
        cx.update(|cx| {
            if let Some((processes, id)) = process {
                processes.update(cx, |processes, cx| processes.finish(id, cx));
            }
            cx.default_global::<Deleting>().0.remove(&folder);
            match deleted {
                Ok(()) => tell_deleted(&main, &folder, branch, cx),
                // `isPermissionDenied`: a program that had the folder open may just be ending.
                Err(error) if cfg!(windows) && !files_first && error.0.to_lowercase().contains("permission denied") => {
                    ask_to_try_again(main, folder, branch, cx);
                }
                Err(error) => deletion_failed(&main, &error, cx),
            }
            cx.default_global::<crate::WorktreesChanged>();
        });
    })
    .detach();
}

/// Nothing is known any more of the worktree that was in `folder`.
pub(crate) fn forget_deleted(folder: &MachinePath, cx: &mut App) {
    // Another worktree in that place is another one.
    trusted_projects::worktree_made(folder, false, cx);
    let recent = jolt_settings::recent_projects::recent_projects();
    for project in recent.iter().filter(|project| project.path.starts_with(folder)) {
        jolt_settings::recent_projects::remove(&project.path);
    }
    crate::forget_project(folder, cx);
}

/// `onWorkingTreeDeleted` and `notifyWorkingTreesDeletedSuccess`, and the branch deleted, which can be restored.
fn tell_deleted(main: &MachinePath, folder: &MachinePath, branch: Option<String>, cx: &mut App) {
    forget_deleted(folder, cx);
    let Some(workbench) = shown_in(main, cx) else { return };
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let text = format!("Deleted worktree `{}`", jolt_ui::notification_balloon::escape_html(&name));
    notify_success(&workbench.downgrade(), "git.working.tree.deleted", "", &text, cx);
    if let (Some(branch), Some(window), Some(repository)) = (branch, ProjectsWindow::find(cx), crate::git::Repository::discover(main, cx)) {
        branch_actions::run(repository, BranchAction::Delete(branch), window.into(), workbench.downgrade(), cx);
    }
}

/// `retryDeletionOnWindows`.
fn ask_to_try_again(main: MachinePathBuf, folder: MachinePathBuf, branch: Option<String>, cx: &mut App) {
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
                delete(main, folder, branch, true, cx);
            }
        };
        AlertDialog::show(options, window, answered, cx);
    });
}

/// `notifyWorktreeAddFailed`.
fn failed(root: &MachinePath, error: &Error, cx: &mut App) {
    tell_error(root, ADD_FAILED, "Worktree creation failed", error, cx);
}

/// `notifyWorkingTreesDeletedError`.
pub(crate) fn deletion_failed(root: &MachinePath, error: &Error, cx: &mut App) {
    tell_error(root, DELETE_FAILED, "Worktree deletion failed", error, cx);
}

/// Whether the worktree in `folder` is being deleted.
pub(crate) fn is_deleting(folder: &MachinePath, cx: &App) -> bool {
    cx.try_global::<Deleting>().is_some_and(|deleting| deleting.0.contains(folder))
}

/// An error of git's, in a dialog when no project is open that could show a notification.
fn tell_error(root: &MachinePath, id: &str, title: &'static str, error: &Error, cx: &mut App) {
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
