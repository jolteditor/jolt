//! The branches of the projects in lists.

use std::collections::HashMap;
use std::path::PathBuf;

use futures::future::BoxFuture;
use gpui::{App, Global};
use jolt_protocol::ReadGitCurrentBranches;

use crate::workers;

/// The branches as they were read last.
#[derive(Clone, Default)]
struct Known(HashMap<PathBuf, String>);

impl Global for Known {}

/// Reads the branches of the projects at `roots`: those that have one. `None` if there is no answer.
pub(crate) fn read(roots: Vec<PathBuf>, cx: &mut App) -> BoxFuture<'static, Option<HashMap<PathBuf, String>>> {
    let answer = workers::ask_local(ReadGitCurrentBranches { folders: workers::folders(&roots) }, cx);
    Box::pin(async move { Some(roots.into_iter().zip(answer.await?).filter_map(|(root, branch)| Some((root, branch?))).collect()) })
}

/// The branches for a popup that opens now: as they were read last if it takes too long to read them.
pub(crate) fn for_popup(roots: Vec<PathBuf>, cx: &mut App) -> HashMap<PathBuf, String> {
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

fn know(branches: Option<HashMap<PathBuf, String>>, cx: &mut App) {
    if let Some(branches) = branches {
        cx.set_global(Known(branches));
    }
}
