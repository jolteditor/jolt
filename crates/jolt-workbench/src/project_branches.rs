//! The branches of the projects in lists.

use std::collections::HashMap;

use futures::future::BoxFuture;
use gpui::{App, Global};
use jolt_protocol::ReadGitCurrentBranches;
use jolt_util::machine_path::{Machine, MachinePathBuf};

use crate::workers;

/// The branches as they were read last.
#[derive(Clone, Default)]
struct Known(HashMap<MachinePathBuf, String>);

impl Global for Known {}

/// Reads the branches of the projects at `roots`: those that have one, on the computers that Jolt is connected to. `None` if there is no
/// answer.
pub(crate) fn read(roots: Vec<MachinePathBuf>, cx: &mut App) -> BoxFuture<'static, Option<HashMap<MachinePathBuf, String>>> {
    let mut machines = workers::by_machine(roots);
    machines.retain(|machine, _| workers::is_connected(machine, cx));
    let read = |(machine, roots): (Machine, Vec<MachinePathBuf>)| {
        let answer = workers::ask_on(&machine, ReadGitCurrentBranches { folders: workers::folders(&roots) }, cx);
        async move { Some(roots.into_iter().zip(answer.await?).filter_map(|(root, branch)| Some((root, branch?))).collect::<Vec<_>>()) }
    };
    let answers = futures::future::join_all(machines.into_iter().map(read));
    Box::pin(async move { Some(answers.await.into_iter().collect::<Option<Vec<_>>>()?.into_iter().flatten().collect()) })
}

/// The branches for a popup that opens now: as they were read last if it takes too long to read them.
pub(crate) fn for_popup(roots: Vec<MachinePathBuf>, cx: &mut App) -> HashMap<MachinePathBuf, String> {
    let answer = read(roots, cx);
    match workers::in_time(answer, cx) {
        Ok(branches) => know(branches, cx),
        Err(answer) => cx
            .spawn(async move |cx| {
                let branches = answer.await;
                cx.update(|cx| know(branches, cx));
            })
            .detach(),
    }
    cx.default_global::<Known>().0.clone()
}

fn know(branches: Option<HashMap<MachinePathBuf, String>>, cx: &mut App) {
    if let Some(branches) = branches {
        cx.set_global(Known(branches));
    }
}
