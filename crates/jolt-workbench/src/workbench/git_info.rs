//! Opens what shows a repository's branches once they are known.

use super::*;
use crate::git::Repository;
use crate::workers;
use jolt_protocol::GitInfo;

impl Workbench {
    /// Goes on once it is known what the project's repository has checked out, its branches, tags and remotes: at once if the worker
    /// tells it in time for what is drawn next. Nothing happens without a repository.
    pub(crate) fn with_repository(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, Repository, GitInfo, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        self.with_info(repository, window, cx, go_on);
    }

    pub(crate) fn with_info(
        &mut self,
        repository: Repository,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, Repository, GitInfo, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let asked = repository.clone();
        let info = Box::pin(async move { asked.info().await });
        workers::detach(workers::then_in(info, self, window, cx, |this, info, window, cx| go_on(this, repository, info, window, cx)));
    }
}
