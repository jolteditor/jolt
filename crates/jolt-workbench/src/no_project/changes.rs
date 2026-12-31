//! What there is to commit and to push in the projects on this computer's home. Git reads it, so only in those that the user trusts.

use std::collections::{HashMap, HashSet, VecDeque};

use gpui::{App, Context, Global, SharedString, Window};
use jolt_git::Pending;
use jolt_protocol::ReadGitPending;
use jolt_settings::trusted_projects::is_trusted;
use jolt_ui::link_label::LinkLabel;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::NoProject;
use crate::project_sidebar::{Changed, TableLine};
use crate::{Showing, Workbench, workers};

/// How many repositories git reads at the same time.
const AT_ONCE: usize = 2;

/// What was known of a project as git read it. It is read again once this is something else.
#[derive(Clone, PartialEq)]
struct State {
    branch: Option<SharedString>,
    changed: Option<Changed>,
}

/// What git said last, for the next time that the home shows.
#[derive(Default)]
struct Known(HashMap<MachinePathBuf, (State, Pending)>);

impl Global for Known {}

fn known<'a>(root: &MachinePath, cx: &'a App) -> Option<&'a (State, Pending)> {
    cx.try_global::<Known>()?.0.get(root)
}

#[derive(Default)]
pub(super) struct Changes {
    waiting: VecDeque<(MachinePathBuf, State)>,
    running: HashSet<MachinePathBuf>,
}

impl NoProject {
    /// Has git read the projects in the table, all of them `again` or those that aren't known as they are now.
    pub(super) fn read_changes(&mut self, again: bool, cx: &mut Context<Self>) {
        if !self.shows_projects() {
            return;
        }
        let is_known = |root: &MachinePath, state: &State| known(root, cx).is_some_and(|(known, _)| known == state);
        let was_waiting: HashSet<MachinePathBuf> = self.changes.waiting.drain(..).map(|(root, _)| root).collect();
        let lines = self.lines(cx).into_iter().filter(|line| line.branch.is_some());
        for line in lines {
            let Some(root) = line.root().filter(|root| is_trusted(root) && !self.changes.running.contains(*root)) else { continue };
            let state = State { branch: line.branch.clone(), changed: line.changed };
            if again || was_waiting.contains(root) || !is_known(root, &state) {
                self.changes.waiting.push_back((root.clone(), state));
            }
        }
        self.read_next(cx);
    }

    fn read_next(&mut self, cx: &mut Context<Self>) {
        while self.changes.running.len() < AT_ONCE
            && let Some((root, state)) = self.changes.waiting.pop_front()
        {
            self.changes.running.insert(root.clone());
            let answer = workers::ask(&root, |folder| ReadGitPending { folder }, cx);
            cx.spawn(async move |this, cx| {
                let pending = answer.await.flatten().unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.changes.running.remove(&root);
                    cx.default_global::<Known>().0.insert(root, (state, pending));
                    // It may have changed in the meantime.
                    this.read_changes(false, cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
}

/// What the line's project has to commit and to push.
pub(super) fn pending(line: &TableLine, cx: &App) -> Pending {
    let Some(root) = line.root().filter(|root| line.branch.is_some() && is_trusted(root)) else { return Pending::default() };
    let known = known(root, cx).map(|(_, pending)| *pending).unwrap_or_default();
    // The project itself knows better.
    Pending { changed: line.changed.map_or(known.changed, |changed| changed.files), ..known }
}

/// The texts of the links, in the words of the [card](crate::project_sidebar) of a project.
pub(super) fn texts(pending: Pending) -> [Option<SharedString>; 2] {
    let files = match pending.changed {
        0 => None,
        1 => Some("1 changed file".into()),
        count => Some(format!("{count} changed files").into()),
    };
    [files, (pending.to_push > 0).then(|| format!("{} to push", pending.to_push).into())]
}

/// The links to what is pending in the project at `root`, in the row `index`.
pub(super) fn links(root: &MachinePath, pending: Pending, index: usize) -> impl Iterator<Item = LinkLabel> {
    let root = root.to_owned();
    texts(pending).into_iter().zip([false, true]).filter_map(move |(text, commits)| {
        let (root, id) = (root.clone(), if commits { "home-commits" } else { "home-files" });
        Some(LinkLabel::new((id, index), text?).on_click(move |_, _, cx| show(root.clone(), commits, cx)))
    })
}

/// Shows the project, and what a link stands for: its changed files, or the commits to push.
fn show(root: MachinePathBuf, commits: bool, cx: &mut App) {
    let show = move |workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| match commits {
        true => workbench.push(window, cx),
        false => workbench.show_commit_tool_window(window, cx),
    };
    crate::open_project(root, Showing::InFront, show, cx);
}
