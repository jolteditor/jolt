// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/GitBranchUtil.java (getDisplayableBranchText)
// - plugins/git4idea/backend/src/ui/branch/GitCurrentBranchPresenter.kt
// - plugins/git4idea/frontend/src/com/intellij/vcs/git/frontend/widget/GitToolbarWidgetAction.kt

//! What the main toolbar's branch widget shows of the repository: the branch, or what it is in the middle of. In a project that isn't
//! trusted it says so.

use std::path::Path;

use gpui::{App, SharedString};
use jolt_git::{Repository, RepositoryState};
use jolt_ui::icons::general;

use crate::branches_popup::truncate_branch_name;
use crate::main_toolbar::bundle;

const GIT: &str = "GitBundle";
const WARNING: &str = "expui/status/warning.svg";

/// `GitCurrentBranchPresenter.Presentation`, without the arrows for incoming and outgoing commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchWidget {
    pub icon: &'static str,
    pub text: SharedString,
    pub tooltip: Option<SharedString>,
}

impl BranchWidget {
    /// For the project at `root`. One that isn't trusted is in safe mode, whether it has a repository or not.
    pub(crate) fn shown(root: &Path, trusted: bool, cx: &App) -> Option<Self> {
        if !trusted {
            let tooltip = "Git and language servers are disabled until you trust this project";
            return Some(Self { icon: WARNING, text: "Safe Mode".into(), tooltip: Some(tooltip.into()) });
        }
        Repository::discover(root).map(|repository| Self::of(&repository, cx))
    }

    pub(crate) fn of(repository: &Repository, cx: &App) -> Self {
        let state = repository.state();
        let detached = state == RepositoryState::Detached;
        let tag = detached.then(|| repository.tag_at_head()).flatten();
        // `GitRepository.calcIcon`.
        let icon = match state {
            RepositoryState::Normal => general::VCS,
            RepositoryState::Detached if tag.is_some() => "new/branchLabel.svg",
            _ => WARNING,
        };
        let branch = match state {
            RepositoryState::Rebasing => repository.rebased_branch(),
            _ => repository.current_branch(),
        };
        let name = branch.as_deref().map(truncate_branch_name).unwrap_or_default();
        let in_the_middle = |key: &str| bundle(GIT, key, &[&name], cx);
        // `getDisplayableBranchText`.
        let text = match state {
            RepositoryState::Normal => name.clone(),
            RepositoryState::Detached => match tag {
                Some(tag) => truncate_branch_name(&tag),
                None => repository.detached_hash().unwrap_or_else(|| bundle(GIT, "git.status.bar.widget.text.unknown", &[], cx)),
            },
            RepositoryState::Merging => in_the_middle("git.status.bar.widget.text.merge"),
            RepositoryState::Rebasing => in_the_middle("git.status.bar.widget.text.rebase"),
            RepositoryState::Grafting => in_the_middle("git.status.bar.widget.text.cherry.pick"),
            RepositoryState::Reverting => in_the_middle("git.status.bar.widget.text.revert"),
        };
        // `GitRepository.calcTooltip`.
        let tooltip = match state {
            RepositoryState::Detached => Some(bundle(GIT, "git.status.bar.widget.tooltip.detached", &[], cx)),
            RepositoryState::Rebasing => Some(bundle(GIT, "git.status.bar.widget.tooltip.rebasing", &[], cx)),
            _ => branch.map(|branch| bundle("DvcsBundle", "tooltip.branch.widget.vcs.branch.name.text", &["Git", &branch], cx)),
        };
        Self { icon, text: text.into(), tooltip: tooltip.map(Into::into) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn shows_what_the_repository_is_in_the_middle_of(cx: &mut gpui::TestAppContext) {
        cx.update(crate::test_support::load_texts);
        let folder = tempfile::tempdir().expect("a folder");
        let run = |args: &[&str]| {
            let settings =
                ["user.name=T", "user.email=t@example.com", "commit.gpgsign=false", "tag.gpgsign=false", "core.hooksPath=/dev/null"];
            let settings = settings.iter().flat_map(|setting| ["-c", setting]);
            let git =
                std::process::Command::new("git").current_dir(folder.path()).args(settings).args(args).env("GIT_EDITOR", "true").output();
            git.expect("git").status.success()
        };
        let git = |args: &[&str]| assert!(run(args), "{args:?}");
        let conflicts = |args: &[&str]| assert!(!run(args), "{args:?} has a conflict");
        let commit = |text: &str| {
            std::fs::write(folder.path().join("a.txt"), text).expect("written");
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", text]);
        };
        git(&["init", "-q", "-b", "main"]);
        commit("first");
        git(&["checkout", "-q", "-b", "topic"]);
        commit("topic");
        git(&["checkout", "-q", "main"]);
        commit("second");
        let repository = Repository::locate(folder.path()).expect("the repository");
        let shown = |cx: &mut gpui::TestAppContext| {
            let widget = cx.update(|cx| BranchWidget::of(&repository, cx));
            (widget.icon, widget.text.to_string(), widget.tooltip.map(|tooltip| tooltip.to_string()).unwrap_or_default())
        };
        let on_main = "Git Branch: main".to_owned();
        assert_eq!(shown(cx), (general::VCS, "main".into(), on_main.clone()));
        conflicts(&["merge", "topic"]);
        assert_eq!(shown(cx), (WARNING, "Merging main".into(), on_main.clone()));
        git(&["merge", "--abort"]);
        conflicts(&["cherry-pick", "topic"]);
        assert_eq!(shown(cx), (WARNING, "Cherry-picking in main".into(), on_main.clone()));
        git(&["cherry-pick", "--abort"]);
        conflicts(&["revert", "--no-edit", "main~1"]);
        assert_eq!(shown(cx), (WARNING, "Reverting in main".into(), on_main));
        git(&["revert", "--abort"]);
        conflicts(&["rebase", "main", "topic"]);
        assert_eq!(shown(cx), (WARNING, "Rebasing topic".into(), "Git: Rebase in progress".into()));
        git(&["rebase", "--abort"]);
        git(&["checkout", "-q", "--detach", "main"]);
        let detached = "Git: Detached HEAD doesn't point to any branch".to_owned();
        let hash = repository.head().expect("a commit")[..8].to_owned();
        assert_eq!(shown(cx), (WARNING, hash, detached.clone()));
        git(&["tag", "v1"]);
        assert_eq!(shown(cx), ("new/branchLabel.svg", "v1".into(), detached));
    }
}
