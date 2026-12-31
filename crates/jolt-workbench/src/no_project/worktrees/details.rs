//! What is changed in a worktree and how large it is. Both take a while to read, so only those in view are.

use std::collections::{HashMap, HashSet};

use futures::future::BoxFuture;
use gpui::{App, Context, Global, Task};
use jolt_git::Pending;
use jolt_protocol::{MeasureGitWorktree, ReadGitWorktreePending};
use jolt_settings::trusted_projects::is_trusted;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::WorktreesPage;
use crate::workers;

/// How many worktrees git reads at the same time.
const AT_ONCE: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Detail {
    pub pending: Option<Pending>,
    /// In bytes.
    pub size: Option<u64>,
}

/// What was read last, for the next time that a page shows.
#[derive(Default)]
struct Known(HashMap<MachinePathBuf, Detail>);

impl Global for Known {}

/// Which of the two is read.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Pending,
    Size,
}

#[derive(Default)]
pub(super) struct Details {
    /// Those that are read, or being read, since they may have changed.
    fresh: HashSet<(Kind, MachinePathBuf)>,
    /// It ends with the page.
    running: HashMap<(Kind, MachinePathBuf), Task<()>>,
}

impl Details {
    pub fn of(&self, root: &MachinePath, cx: &App) -> Detail {
        cx.try_global::<Known>().and_then(|known| known.0.get(root)).copied().unwrap_or_default()
    }

    /// Something may have changed them.
    pub fn read_again(&mut self) {
        self.fresh.clear();
    }

    fn can_start(&self, kind: Kind) -> bool {
        let most = if kind == Kind::Size { 1 } else { AT_ONCE };
        self.running.keys().filter(|(running, _)| *running == kind).count() < most
    }
}

impl WorktreesPage {
    /// Has the next rows in view read that aren't yet.
    pub(super) fn read_details(&mut self, cx: &mut Context<Self>) {
        let git_runs = is_trusted(&self.root);
        for kind in [Kind::Pending, Kind::Size] {
            while self.details.can_start(kind) && (git_runs || kind == Kind::Size) {
                let mut roots = self.visible().filter_map(|at| self.shown_row(at)).map(|row| row.root().clone());
                let next = roots.find(|root| !self.details.fresh.contains(&(kind, root.clone())));
                let Some(root) = next else { break };
                self.details.fresh.insert((kind, root.clone()));
                self.read_detail(kind, root, cx);
            }
        }
    }

    fn read_detail(&mut self, kind: Kind, root: MachinePathBuf, cx: &mut Context<Self>) {
        let read: BoxFuture<'static, Detail> = match kind {
            Kind::Pending => {
                let worktree = workers::folder(&root);
                let pending = workers::ask(&self.root, |folder| ReadGitWorktreePending { folder, worktree }, cx);
                Box::pin(async move { Detail { pending: pending.await.flatten(), size: None } })
            }
            Kind::Size => {
                let size = workers::ask(&root, |folder| MeasureGitWorktree { folder }, cx);
                Box::pin(async move { Detail { pending: None, size: size.await.flatten() } })
            }
        };
        let key = (kind, root.clone());
        let task = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                let known = cx.default_global::<Known>().0.entry(root.clone()).or_default();
                match kind {
                    Kind::Pending => known.pending = read.pending,
                    Kind::Size => known.size = read.size,
                }
                this.details.running.remove(&(kind, root));
                // The next one is read as this one shows.
                cx.notify();
            })
            .ok();
        });
        self.details.running.insert(key, task);
    }
}
