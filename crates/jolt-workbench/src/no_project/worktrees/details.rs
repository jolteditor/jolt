//! What is changed in a worktree and how large it is. Both take a while to read, so only those in view are.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, AppContext as _, Context, Global};
use jolt_git::Pending;
use jolt_settings::trusted_projects::is_trusted;

use super::WorktreesPage;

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
struct Known(HashMap<PathBuf, Detail>);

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
    fresh: HashSet<(Kind, PathBuf)>,
    running: Vec<Kind>,
    /// Ends the reading of a size as the page goes.
    stopped: Stopped,
}

#[derive(Default)]
struct Stopped(Arc<AtomicBool>);

impl Drop for Stopped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Details {
    pub fn of(&self, root: &Path, cx: &App) -> Detail {
        cx.try_global::<Known>().and_then(|known| known.0.get(root)).copied().unwrap_or_default()
    }

    /// Something may have changed them.
    pub fn read_again(&mut self) {
        self.fresh.clear();
    }

    fn can_start(&self, kind: Kind) -> bool {
        let most = if kind == Kind::Size { 1 } else { AT_ONCE };
        self.running.iter().filter(|running| **running == kind).count() < most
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

    fn read_detail(&mut self, kind: Kind, root: PathBuf, cx: &mut Context<Self>) {
        let (Some(repository), Some(row)) = (self.repository.clone(), self.rows().iter().find(|row| *row.root() == root)) else { return };
        let worktree = row.worktree.clone();
        let others = self.rows().iter().map(|row| row.root()).filter(|other| **other != root && other.starts_with(&root));
        let others: HashSet<PathBuf> = others.cloned().collect();
        self.details.running.push(kind);
        let stopped = self.details.stopped.0.clone();
        let read = cx.background_spawn(async move {
            match kind {
                Kind::Pending => {
                    let pending = repository.pending_in(&worktree, is_trusted(&worktree.path));
                    Detail { pending: pending.ok(), size: None }
                }
                Kind::Size => Detail { pending: None, size: size_of(&worktree.path, &others, &stopped) },
            }
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                let known = cx.default_global::<Known>().0.entry(root).or_default();
                match kind {
                    Kind::Pending => known.pending = read.pending,
                    Kind::Size => known.size = read.size,
                }
                let at = this.details.running.iter().position(|running| *running == kind);
                at.map(|at| this.details.running.swap_remove(at));
                // The next one is read as this one shows.
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// How much of the disk the files in `folder` take, without the `others` in it. None if it is `stopped`.
fn size_of(folder: &Path, others: &HashSet<PathBuf>, stopped: &AtomicBool) -> Option<u64> {
    let mut folders = vec![folder.to_owned()];
    let mut size = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if stopped.load(Ordering::Relaxed) {
                return None;
            }
            // A link's own, not that of what it leads to.
            let Ok(metadata) = entry.metadata() else { continue };
            if !metadata.is_dir() {
                size += taken(&metadata);
            } else if others.is_empty() || !others.contains(&entry.path()) {
                folders.push(entry.path());
            }
        }
    }
    Some(size)
}

#[cfg(unix)]
fn taken(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    // Of this size on every system.
    const BLOCK: u64 = 512;
    metadata.blocks() * BLOCK
}

#[cfg(not(unix))]
fn taken(metadata: &std::fs::Metadata) -> u64 {
    metadata.len()
}

#[cfg(test)]
#[test]
fn the_size_leaves_out_other_worktrees() {
    let folder = tempfile::tempdir().expect("a folder");
    let write = |name: &str, size: usize| {
        let path = folder.path().join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
        std::fs::write(path, vec![1; size]).expect("it is written");
    };
    write("a/b.txt", 300_000);
    write("c.txt", 100_000);
    write("other/d.txt", 800_000);
    let size = |others: &[&str], stopped: bool| {
        let others = others.iter().map(|name| folder.path().join(name)).collect();
        size_of(folder.path(), &others, &AtomicBool::new(stopped))
    };
    let is_about = |size: Option<u64>, all: u64| size.is_some_and(|size| (all..all + 50_000).contains(&size));
    assert!(is_about(size(&["other"], false), 400_000));
    assert!(is_about(size(&[], false), 1_200_000));
    assert_eq!(size(&[], true), None);
}
