//! Deletes the worktrees of a repository whose commits are all in its main branch, except those that are open or have changed files.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use futures::StreamExt as _;
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString};
use jolt_git::{Error, Repository, Worktree};
use jolt_settings::trusted_projects::is_trusted;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};

use crate::OpenProjects;
use crate::projects_window;
use crate::worktree_operations::{self, counted, repository_of};

/// How many worktrees git looks at the same time.
const AT_ONCE: usize = 4;

/// Those that go on, by the folders that the repositories' worktrees share.
#[derive(Default)]
pub(crate) struct Sweeps(HashMap<PathBuf, Sweep>);

impl Global for Sweeps {}

/// How far the merged worktrees of a repository are looked at, or deleted.
#[derive(Default)]
pub(crate) struct Sweep {
    is_deleting: bool,
    done: usize,
    total: usize,
    is_stopped: bool,
    pub gone: HashSet<PathBuf>,
}

impl Sweep {
    pub fn text(&self) -> SharedString {
        let what = if self.is_deleting { "Deleting" } else { "Checking" };
        match self.total {
            0 => format!("{what}\u{2026}").into(),
            total => format!("{what} {} of {total}\u{2026}", (self.done + 1).min(total)).into(),
        }
    }
}

/// What goes on in the repository whose worktrees share the folder `shared`.
pub(crate) fn sweep<'a>(shared: &Path, cx: &'a App) -> Option<&'a Sweep> {
    cx.try_global::<Sweeps>()?.0.get(shared)
}

/// Stops before the next worktree.
pub(crate) fn stop(shared: &Path, cx: &mut App) {
    if let Some(sweep) = cx.default_global::<Sweeps>().0.get_mut(shared) {
        sweep.is_stopped = true;
    }
}

/// Stops if nothing is being deleted, as nobody waits for the question.
pub(crate) fn stop_checking(shared: &Path, cx: &mut App) {
    if sweep(shared, cx).is_some_and(|sweep| !sweep.is_deleting) {
        stop(shared, cx);
    }
}

/// A worktree that can go, and its last commit.
#[derive(Clone)]
struct Merged {
    worktree: Worktree,
    commit: String,
}

/// Why merged worktrees are kept, and how many for each reason.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Kept {
    open: usize,
    changed: usize,
    locked: usize,
}

impl Kept {
    fn text(self) -> Option<String> {
        let reasons = [(self.open, "open"), (self.changed, "with changed files"), (self.locked, "locked")];
        let reasons: Vec<_> = reasons.iter().filter(|(count, _)| *count > 0).map(|(count, reason)| format!("{count} {reason}")).collect();
        (!reasons.is_empty()).then(|| reasons.join(", "))
    }
}

/// What is asked before `count` worktrees go whose commits are in `main`.
fn question(count: usize, main: &str, kept: Kept) -> String {
    let whose = if count == 1 { "Its" } else { "Their" };
    let kept = kept.text().map(|kept| format!(" Kept: {kept}.")).unwrap_or_default();
    format!("Delete {}?\n{whose} commits are in {main}.{kept}", counted(count, "worktree"))
}

/// Looks for the merged worktrees of the repository of the project in `root`, asks whether to delete them, and does it.
pub(crate) fn delete_merged(root: PathBuf, cx: &mut App) {
    let Some(repository) = repository_of(&root) else { return };
    let shared = repository.shared_dir();
    let sweeps = &mut cx.default_global::<Sweeps>().0;
    if sweeps.contains_key(&shared) {
        return;
    }
    sweeps.insert(shared.clone(), Sweep::default());
    cx.spawn(async move |cx| {
        let found = find(&repository, &shared, cx).await;
        cx.update(|cx| {
            let is_stopped = sweep(&shared, cx).is_none_or(|sweep| sweep.is_stopped);
            cx.default_global::<Sweeps>().0.remove(&shared);
            match found {
                _ if is_stopped => {}
                Ok((main, merged, kept)) => ask(root, repository, shared, main, merged, kept, cx),
                Err(error) => worktree_operations::deletion_failed(&root, &error, cx),
            }
        });
    })
    .detach();
}

/// The merged worktrees that can go, after the name of the main branch, and why others can't.
async fn find(repository: &Repository, shared: &Path, cx: &mut AsyncApp) -> Result<(String, Vec<Merged>, Kept), Error> {
    let read = {
        let repository = repository.clone();
        cx.background_spawn(async move {
            let worktrees = repository.worktrees();
            repository.worktree_commits(&worktrees).map(|commits| (worktrees, commits))
        })
    };
    let (worktrees, commits) = read.await?;
    let mut kept = Kept::default();
    let folders: Vec<PathBuf> = worktrees.iter().map(|worktree| worktree.path.clone()).collect();
    let is_open = cx.update(|cx| {
        let open: Vec<PathBuf> = cx.default_global::<OpenProjects>().0.iter().map(|project| project.root.clone()).collect();
        move |folder: &Path| open.iter().any(|root| root.starts_with(folder))
    });
    let mut merged = Vec::new();
    for worktree in worktrees {
        let Some(commit) = commits.last.get(&worktree.path).filter(|commit| commit.is_merged && !worktree.is_main) else { continue };
        let has_others = folders.iter().any(|folder| *folder != worktree.path && folder.starts_with(&worktree.path));
        if is_open(&worktree.path) {
            kept.open += 1;
        } else if worktree.is_locked {
            kept.locked += 1;
        } else if !has_others && worktree.path.exists() {
            merged.push(Merged { commit: commit.hash.clone(), worktree });
        }
    }
    cx.update(|cx| {
        if let Some(sweep) = cx.default_global::<Sweeps>().0.get_mut(shared) {
            sweep.total = merged.len();
        }
    });
    let mut looked_at = futures::stream::iter(merged)
        .map(|merged| {
            let (repository, is_trusted) = (repository.clone(), is_trusted(&merged.worktree.path));
            cx.background_spawn(async move {
                // What can't be told stays.
                let is_unchanged = repository.pending_in(&merged.worktree, is_trusted).is_ok_and(|pending| pending.changed == 0);
                (merged, is_unchanged)
            })
        })
        .buffered(AT_ONCE);
    let mut merged = Vec::new();
    while let Some((one, is_unchanged)) = looked_at.next().await {
        if is_unchanged {
            merged.push(one);
        } else {
            kept.changed += 1;
        }
        let goes_on = cx.update(|cx| {
            let sweep = cx.default_global::<Sweeps>().0.get_mut(shared)?;
            sweep.done += 1;
            (!sweep.is_stopped).then_some(())
        });
        if goes_on.is_none() {
            break;
        }
    }
    Ok((commits.main.unwrap_or_default(), merged, kept))
}

fn ask(root: PathBuf, repository: Repository, shared: PathBuf, main: String, merged: Vec<Merged>, kept: Kept, cx: &mut App) {
    let count = merged.len();
    let is_any = count > 0;
    let message = match kept.text() {
        _ if is_any => question(count, &main, kept),
        Some(kept) => format!("No worktrees to delete.\nKept: {kept}."),
        None => "No worktrees to delete.".into(),
    };
    let delete = if count == 1 { "Delete Worktree" } else { "Delete Worktrees" };
    let options = AlertOptions {
        title: "Delete Merged Worktrees".into(),
        message: message.into(),
        options: if is_any { vec![delete.into(), "&Cancel".into()] } else { vec!["OK".into()] },
        default: 0,
        icon: if is_any { AlertIcon::Question } else { AlertIcon::Information },
        do_not_ask: is_any.then(|| if count == 1 { "Also delete the branch".into() } else { "Also delete the branches".into() }),
        help: None,
    };
    let answered = move |choice: Option<usize>, with_branches: bool, cx: &mut App| {
        if choice == Some(0) && is_any {
            delete_all(root, repository, shared, merged, with_branches, cx);
        }
    };
    projects_window::with_window(cx, move |_, window, cx| {
        if !jolt_ui::dialog::has_modal(cx) {
            AlertDialog::show_already_checked(options, window, answered, cx);
        }
    });
}

/// Deletes them one after the other. One that was opened or has changed in the meantime stays.
fn delete_all(root: PathBuf, repository: Repository, shared: PathBuf, merged: Vec<Merged>, with_branches: bool, cx: &mut App) {
    let protected = crate::update_process::git_options(cx).protected_branches;
    let sweep = Sweep { is_deleting: true, total: merged.len(), ..Sweep::default() };
    cx.default_global::<Sweeps>().0.insert(shared.clone(), sweep);
    cx.spawn(async move |cx| {
        let mut failed = Vec::new();
        for Merged { worktree, commit } in merged {
            let folder = worktree.path.clone();
            let goes_on = cx.update(|cx| {
                let goes_on = self::sweep(&shared, cx).is_some_and(|sweep| !sweep.is_stopped);
                goes_on.then(|| OpenProjects::at(&folder, cx).is_none())
            });
            let Some(is_closed) = goes_on else { break };
            let branch =
                worktree.branch.clone().filter(|branch| with_branches && !crate::push_dialog::is_branch_protected(branch, &protected));
            let (repository, is_trusted) = (repository.clone(), is_trusted(&folder));
            let deleted = cx.background_spawn(async move {
                if !is_closed || !repository.remove_unchanged_worktree(&worktree, &commit, is_trusted)? {
                    return Ok(false);
                }
                // Another worktree that has the branch keeps it.
                if let Some(branch) =
                    branch.filter(|branch| !repository.worktrees().iter().any(|other| other.branch.as_ref() == Some(branch)))
                {
                    repository.delete_branch(&branch, true).map_err(|error| Error(format!("{branch}: {error:?}")))?;
                }
                Ok(true)
            });
            let deleted = deleted.await;
            cx.update(|cx| {
                // Its folder may be gone though its branch isn't.
                let is_gone = !folder.exists();
                if is_gone {
                    worktree_operations::forget_deleted(&folder, cx);
                }
                if let Some(sweep) = cx.default_global::<Sweeps>().0.get_mut(&shared) {
                    sweep.done += 1;
                    sweep.gone.extend(is_gone.then_some(folder));
                }
            });
            failed.extend(deleted.err());
        }
        cx.update(|cx| {
            cx.default_global::<Sweeps>().0.remove(&shared);
            cx.default_global::<crate::WorktreesChanged>();
            if !failed.is_empty() {
                let texts: Vec<_> = failed.iter().map(|error: &Error| error.presentable()).collect();
                worktree_operations::deletion_failed(&root, &Error(texts.join("\n")), cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
#[test]
fn what_the_question_says() {
    let kept = |open, changed, locked| Kept { open, changed, locked };
    assert_eq!(question(26, "main", kept(0, 0, 0)), "Delete 26 worktrees?\nTheir commits are in main.");
    assert_eq!(question(1, "master", kept(1, 2, 0)), "Delete 1 worktree?\nIts commits are in master. Kept: 1 open, 2 with changed files.");
    assert_eq!(kept(0, 0, 3).text().as_deref(), Some("3 locked"));
}
