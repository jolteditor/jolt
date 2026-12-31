// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lsp-impl/src/impl/features/highlightingCommon/LspHighlightingCache.kt.

//! When to ask the servers that don't tell by themselves for the problems in the open files.
//!
//! IntelliJ asks about a file when it is shown or changes, and otherwise only if the server says that there may be news.
//! Servers don't say so where a change in one open file makes problems in another (the protocol's `interFileDependencies`),
//! so Jolt asks about the others too, after the changed one.

use std::time::Duration;

use futures::future::{Either, select};
use gpui::{Context, Task};
use jolt_lsp::Pulled;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::{LanguageServers, Running};

/// `LspHighlightingCache.DIAGNOSTICS_QUIESCENCE_DELAY`: how long nothing must change before a server is asked.
const QUIET: Duration = Duration::from_millis(250);
/// `LspPullDiagnosticsCache.PULL_DIAGNOSTICS_TIMEOUT`.
const PATIENCE: Duration = Duration::from_secs(60);

/// The files a server is to be asked about, the next one first.
#[derive(Default)]
pub(super) struct Questions {
    files: Vec<MachinePathBuf>,
    /// Asks about one after the other. Dropping it takes back the question that the server has.
    task: Option<Task<()>>,
}

/// `first`, then those shown, then the others, each once.
fn in_order(first: Vec<MachinePathBuf>, others: impl IntoIterator<Item = MachinePathBuf>, shown: &[MachinePathBuf]) -> Vec<MachinePathBuf> {
    let (seen, hidden): (Vec<_>, Vec<_>) = others.into_iter().partition(|path| shown.contains(path));
    let mut files: Vec<MachinePathBuf> = Vec::new();
    for path in first.into_iter().chain(seen).chain(hidden) {
        if !files.contains(&path) {
            files.push(path);
        }
    }
    files
}

impl LanguageServers {
    /// The text of `path` has changed, and the servers know.
    pub(super) fn problems_may_differ(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        let shown = self.editors.read(cx).shown_paths();
        for running in self.running.iter_mut().filter(|running| running.open.contains(path)) {
            if !running.client.is_asked_for_diagnostics() {
                continue;
            }
            let mut others = std::mem::take(&mut running.questions.files);
            if running.client.diagnostics_depend_on_other_files() {
                others.extend(running.in_tab_order(&self.editors.read(cx).tab_paths()));
            }
            running.questions.files = in_order(vec![path.to_owned()], others, &shown);
            running.ask(QUIET, cx);
        }
    }

    /// These files are new to the server, which is asked at once.
    pub(super) fn ask_about_opened(&mut self, run: usize, opened: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let shown = self.editors.read(cx).shown_paths();
        let Some(running) = self.running.iter_mut().find(|running| running.run == run) else { return };
        if opened.is_empty() || !running.client.is_asked_for_diagnostics() {
            return;
        }
        let others = std::mem::take(&mut running.questions.files);
        running.questions.files = in_order(in_order(Vec::new(), opened, &shown), others, &shown);
        running.ask(Duration::ZERO, cx);
    }

    /// The server says that there may be news (`refreshDiagnostics`).
    pub(super) fn ask_again(&mut self, index: usize, cx: &mut Context<Self>) {
        let (shown, tabs) = (self.editors.read(cx).shown_paths(), self.editors.read(cx).tab_paths());
        let running = &mut self.running[index];
        if !running.client.is_asked_for_diagnostics() {
            return;
        }
        running.open.iter().for_each(|path| running.client.forget_pulled(path));
        running.questions.files = in_order(Vec::new(), running.in_tab_order(&tabs), &shown);
        running.ask(QUIET, cx);
    }
}

impl Running {
    fn in_tab_order(&self, tabs: &[MachinePathBuf]) -> Vec<MachinePathBuf> {
        tabs.iter().filter(|path| self.open.contains(*path)).cloned().collect()
    }

    fn ask(&mut self, mut delay: Duration, cx: &mut Context<LanguageServers>) {
        let (run, client) = (self.run, self.client.clone());
        self.questions.task = Some(cx.spawn(async move |this, cx| {
            loop {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                delay = Duration::ZERO;
                let next = this.read_with(cx, |this, _| {
                    let running = this.running.iter().find(|running| running.run == run)?;
                    running.questions.files.first().cloned()
                });
                let Ok(Some(path)) = next else { return };
                let asked = async {
                    let asked = client.pull_diagnostics(&path)?;
                    let patience = cx.background_executor().timer(PATIENCE);
                    match select(Box::pin(asked), patience).await {
                        Either::Left((pulled, _)) => Some(pulled),
                        Either::Right(_) => None,
                    }
                };
                if asked.await == Some(Pulled::Outdated) {
                    delay = QUIET;
                    continue;
                }
                let done = this.update(cx, |this, _| {
                    if let Some(running) = this.running.iter_mut().find(|running| running.run == run) {
                        running.questions.files.retain(|file| *file != path);
                    }
                });
                if done.is_err() {
                    return;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changed_file_comes_first() {
        let paths = |names: &[&str]| names.iter().map(MachinePathBuf::from).collect::<Vec<_>>();
        let files = in_order(paths(&["c"]), paths(&["a", "b", "c", "d"]), &paths(&["d", "c"]));
        assert_eq!(files, paths(&["c", "d", "a", "b"]));
    }
}
