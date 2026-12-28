// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/VcsPushDialog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushLog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/PushController.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/SingleRepositoryNode.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/CommitNode.java
// - platform/dvcs-api/src/com/intellij/dvcs/push/PushSettings.java
// - plugins/git4idea/backend/src/push/GitPushSupport.java
// - plugins/git4idea/backend/src/push/GitPushTargetPanel.java
// - plugins/git4idea/backend/src/push/GitPushOptionsPanel.java
// - plugins/git4idea/backend/src/config/GitSharedSettings.java

//! The Push dialog (`VcsPushDialog`) for a project's one Git repository: the push log (`PushLog`),
//! a tree of the current branch's target and the commits a push sends beside the selected
//! commits' changes, the push options in the south panel (`GitPushOptionsPanel`), and Push, an
//! option button whose option is Force Push.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Size, StatefulInteractiveElement as _, Styled, Window, canvas, div, px, size,
};
use jolt_git::{Commit, Ref, RefKind, Repository};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment, FragmentLink, TEXT_BORDER, fragments_width};
use jolt_ui::combo_box::ComboBox;
use jolt_ui::current_theme::tree;
use jolt_ui::icons::general;
use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::splitter::Splitter;
use jolt_ui::text_icon::TextIcon;
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow, TreeStyle};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics};

use crate::change_diff::ChangeRequest;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, TreeKind, show_browser_menu, with_view_options};
use crate::commit_details;
use crate::log_changes::{CommitChanges, LogChange, zip_changes};
use crate::stage_tree::{self, Place};

/// `PushLog`'s preferred size (`setPreferredSize(new JBDimension(800, 450))`).
const LOG_WIDTH: f32 = 800.;
const LOG_HEIGHT: f32 = 450.;
/// `VcsPushDialog.OptionsPanel` under the log: its top border (`emptyTop(2)`) with nothing in it,
/// as Git's options go to the south panel.
const OPTIONS_PANEL_HEIGHT: f32 = 2.;
/// The log's tree and changes, side by side (`Vcs.Push.Splitter.Tree.Proportion`'s default).
const TREE_PROPORTION: f32 = 0.5;
/// The changes over the commit's details (`Vcs.Push.Splitter.Details.Proportion`'s default).
const DETAILS_PROPORTION: f32 = 0.67;
/// Whether the details show (`PushSettings.SHOW_DETAILS_PANEL`, on by default).
const SHOW_DETAILS_KEY: &str = "Vcs.Push.Settings.SHOW_DETAILS_PANEL";
/// The tree's border (`JBUI.Borders.emptyTop(10)`).
const TREE_TOP: f32 = 10.;
/// A repository row's ipad when it shows no check box (`JBUI.insets(0, 10)`).
const REPOSITORY_IPAD: f32 = 10.;
/// The commits a repository row shows before its "..." row
/// (`PushController.DEFAULT_CHILDREN_PRESENTATION_NUMBER`).
const VISIBLE_COMMITS: usize = 20;
/// `createSouthOptionsPanel`'s insets (`ins 0 20 0 0`).
const OPTIONS_LEFT: f32 = 20.;
/// `GitPushOptionsPanel.calcStrutWidth(8, myPushTags, myPushTagsMode)`: 8 less the combo's left
/// inset and the check box's right one, none with text.
const TAGS_STRUT: f32 = 8. - jolt_ui::combo_box::INSETS;
/// `push.dialog.push.tags`, with ": " as the tag mode follows it (`--follow-tags` is supported).
const PUSH_TAGS: &str = "Push tags: ";
/// `GitPushTagMode`'s titles and arguments.
const TAG_MODES: [(&str, &str); 2] = [("All", "--tags"), ("Current Branch", "--follow-tags")];
/// Where the chosen tag mode is kept (`GitVcsSettings.PUSH_TAGS`, saved by `GitPusher`).
const TAG_MODE_KEY: &str = "git.push.tags";
/// `BranchLabels`: the label's insets and corner arc.
const LABEL_INSETS: f32 = 2.;
const LABEL_ROUND: f32 = 4.;
/// `SimpleColoredComponent.myIconTextGap`.
const ICON_TEXT_GAP: f32 = 2.;
/// What the tree's commits start with (`CommitNode.render`).
const COMMIT_INDENT: &str = "   ";

/// Where a push goes (`GitPushTarget`): a remote's branch, new when the remote doesn't have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PushTarget {
    pub remote: String,
    /// The branch's name on the remote (`getNameForRemoteOperations`).
    pub branch: String,
    pub new_branch: bool,
}

/// What the branch is called that a commit of no branch is pushed to.
const DETACHED: &str = "detached";

impl PushTarget {
    /// `GitPushSupport.getDefaultTarget`: the branch that the source's branch tracks, else one of its name on the default
    /// remote (`origin`, or the first), new unless the remote has it. A commit of no branch goes to one named as the
    /// `current` branch, or to a new one.
    pub(crate) fn default_for(source: &PushSource, current: Option<&str>, refs: &[Ref], remotes: &[String]) -> Option<Self> {
        let tracked = source
            .branch()
            .and_then(|branch| refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == branch).and_then(|r| r.upstream.clone()));
        if let Some((remote, upstream)) = tracked {
            let branch = upstream.strip_prefix(&format!("{remote}/")).unwrap_or(&upstream).to_owned();
            return Some(Self { remote, branch, new_branch: false });
        }
        // `GitUtil.getDefaultOrFirstRemote`.
        let remote = remotes.iter().find(|remote| *remote == "origin").or_else(|| remotes.first())?.clone();
        let exists = |name: &str| refs.iter().any(|r| r.kind == RefKind::RemoteBranch && r.name == format!("{remote}/{name}"));
        let branch = source.branch().or(current).map(str::to_owned).unwrap_or_else(|| {
            // `UniqueNameGenerator`.
            let numbered = (2..).map(|number| format!("{DETACHED}{number}"));
            std::iter::once(DETACHED.to_owned()).chain(numbered).find(|name| !exists(name)).expect("one of endless names is free")
        });
        let new_branch = !exists(&branch);
        Some(Self { remote, branch, new_branch })
    }

    /// The remote branch as the log names it (`origin/master`).
    pub(crate) fn remote_branch(&self) -> String {
        format!("{}/{}", self.remote, self.branch)
    }

    /// `GitSharedSettings.isBranchProtected`: a pattern of the settings' "Protected branches"
    /// (`master;main` by default) matching the whole name.
    pub(crate) fn is_protected(&self, patterns: &str) -> bool {
        is_branch_protected(&self.branch, patterns)
    }
}

/// `GitSharedSettings.isBranchProtected`: whether one of the `;`-separated patterns matches the
/// whole branch name.
pub(crate) fn is_branch_protected(branch: &str, patterns: &str) -> bool {
    patterns
        .split(';')
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .any(|pattern| regex::Regex::new(&format!("^{pattern}$")).is_ok_and(|pattern| pattern.is_match(branch)))
}

/// `GitPushSource`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PushSource {
    Branch(String),
    /// A branch up to one of its commits.
    Revision {
        branch: String,
        hash: String,
    },
    /// A commit that belongs to no branch, or to none that matters.
    Detached(String),
}

impl PushSource {
    /// `GitPushSupport.getSource`: the current branch, or HEAD's commit while no branch is checked out.
    fn current(repository: &Repository) -> Option<Self> {
        repository.current_branch().map(Self::Branch).or_else(|| repository.head().map(Self::Detached))
    }

    pub(crate) fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch(branch) | Self::Revision { branch, .. } => Some(branch),
            Self::Detached(_) => None,
        }
    }

    pub(crate) fn is_branch(&self) -> bool {
        matches!(self, Self::Branch(_))
    }

    /// What git is to push.
    pub(crate) fn revision(&self) -> String {
        match self {
            Self::Branch(branch) => format!("refs/heads/{branch}"),
            Self::Revision { hash, .. } | Self::Detached(hash) => hash.clone(),
        }
    }

    pub(crate) fn presentation(&self) -> String {
        match self {
            Self::Branch(branch) => branch.clone(),
            Self::Revision { hash, .. } | Self::Detached(hash) => crate::change_diff::short_hash(hash).to_owned(),
        }
    }
}

/// What the dialog decided to push (`PushSpec` with `GitPushOptionsPanel`'s value).
pub(crate) struct PushRequest {
    pub source: PushSource,
    pub target: PushTarget,
    /// `shouldSetUpstream`: a new branch that the source, a branch itself, doesn't track yet.
    pub set_upstream: bool,
    pub tag_mode: Option<String>,
    /// The remote branch's commit as the repository last saw it, which a force push with lease
    /// expects (`GitPushOperation.doPush`).
    pub expected_hash: String,
    /// Whether the target is the branch the source tracks (`pushingToNotTrackedBranch` is not).
    pub tracked_target: bool,
    /// Whether the source is the current branch (`pushingNotCurrentBranch` is not).
    pub current_source: bool,
}

/// A row of the tree: the repository's (its source and target), a commit, or "..." for more.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PushNode {
    Repository,
    Commit(usize),
    More,
}

pub(crate) struct PushDialog {
    repository: Repository,
    root: PathBuf,
    source: Option<PushSource>,
    /// Whether `source` is the current branch.
    current_source: bool,
    target: Option<PushTarget>,
    tracked: bool,
    has_remotes: bool,
    remote_hash: Option<String>,
    /// The outgoing commits, newest first, once loaded.
    commits: Option<Vec<Commit>>,
    visible: usize,
    /// The pointer is on the "..." row's link.
    more_hovered: bool,
    this: gpui::WeakEntity<Self>,
    tree: Entity<Tree<PushNode>>,
    changes_tree: Entity<ChangesTree>,
    /// `PushLog.myChangesLoadingPane`.
    changes_loading: Entity<LoadingDecorator>,
    menu: ContextMenu,
    /// The commits' texts for the tree's speed search (`CommitNode`'s `toString`: the short hash and
    /// the subject in parentheses).
    commit_search_texts: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    commit_changes: HashMap<String, Vec<LogChange>>,
    /// The shown changes, merged over the selected commits.
    shown_changes: Vec<LogChange>,
    selection: u64,
    push_tags: bool,
    tag_mode: Entity<ComboBox>,
    tag_mode_width: f32,
    /// The settings' protected branches.
    protected: String,
    show_details: bool,
    /// The selected commit's details (`CommitDetailsPanel.setCommit`), for one selected commit.
    details: Option<commit_details::Details>,
    details_refs: commit_details::RefsState,
    /// The details' viewport, as last laid out.
    details_viewport: Rc<Cell<(f32, f32)>>,
    details_scroll: ScrollHandle,
}

impl PushDialog {
    /// The dialog pushing `source`, or else what is checked out.
    pub fn new(repository: Repository, root: PathBuf, source: Option<PushSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let current = repository.current_branch();
        let source = source.or_else(|| PushSource::current(&repository));
        let current_source = matches!(&source, Some(PushSource::Branch(branch)) if Some(branch) == current.as_ref());
        let refs = repository.refs().unwrap_or_default();
        let remotes = repository.remotes().unwrap_or_default();
        let target = source.as_ref().and_then(|source| PushTarget::default_for(source, current.as_deref(), &refs, &remotes));
        let tracked = source
            .as_ref()
            .and_then(PushSource::branch)
            .is_some_and(|branch| refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == branch && r.upstream.is_some()));
        let remote_hash = target.as_ref().and_then(|target| {
            let name = target.remote_branch();
            refs.iter().find(|r| r.kind == RefKind::RemoteBranch && r.name == name).map(|r| r.target.clone())
        });
        let view = cx.weak_entity();
        // `PushLog`'s tree: the theme's indents, no insets but 10 above, each row its renderer's
        // height (`setRowHeight(0)`), the selection across the row (`WideSelectionTreeUI`).
        let mut layout = TreeLayout::from_theme(cx);
        layout.inset_left = 0.;
        layout.inset_right = 0.;
        layout.inset_top = TREE_TOP;
        layout.inset_bottom = 0.;
        layout.row_height = row_height(cx);
        let commit_search_texts: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
        let tree = cx.new(|cx| {
            let renderer = {
                let view = view.clone();
                move |row: &TreeRow<PushNode>, state: CellState, window: &mut Window, cx: &mut App| {
                    let Some(view) = view.upgrade() else { return jolt_ui::tree::paint_nothing() };
                    view.read(cx).render_row(row, state, window, cx)
                }
            };
            let mut tree = Tree::new(layout, renderer, cx).style(TreeStyle::Wide);
            tree.leave_enter_to_dialog();
            let measured = view.clone();
            tree.set_cell_width(move |row, window, cx| measured.upgrade().map_or(0., |view| view.read(cx).row_width(row, window, cx)));
            // `PushLog`'s speed search: a repository by its name, other nodes by their `toString`: a
            // commit's short hash and subject, and the "..." link's node, which has none of its own,
            // by its component's class (`Object.toString`). Its renderer (`CheckboxTreeCellRenderer`)
            // appends the text after the highlighting has run, so no match is marked.
            let (texts, name) = (commit_search_texts.clone(), root_name);
            tree.set_search_text(move |node: &PushNode| match node {
                PushNode::Repository => name.clone(),
                PushNode::Commit(index) => texts.borrow().get(*index).cloned().unwrap_or_default(),
                PushNode::More => "com.intellij.dvcs.push.ui.VcsLinkedTextComponent".to_owned(),
            });
            // `PushLog`'s tree: what `CommitNode.getTooltip` tells about a commit, over its text.
            let commit_of = |view: &gpui::WeakEntity<Self>, node: &PushNode, cx: &App| {
                let PushNode::Commit(index) = node else { return None };
                view.upgrade()?.read(cx).commits.as_ref()?.get(*index).cloned()
            };
            let (texts, places) = (view.clone(), view.clone());
            tree.set_tooltips(
                move |node, cx| commit_of(&texts, node, cx).map(|commit| commit_tooltip(&commit, cx)),
                move |row, window, cx| {
                    let Some(commit) = commit_of(&places, &row.id, cx) else { return 0. ..0. };
                    let start = row_x(row.depth, cx.theme());
                    start..start + 2. * TEXT_BORDER + fragments_width(&commit_fragments(&commit.subject, gpui::black(), cx), window, cx)
                },
            );
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<PushNode>, cx| match event {
            TreeEvent::SelectionChanged(_) => this.selection_changed(cx),
            _ => {}
        })
        .detach();
        // `PushLogChangesBrowser`'s tree, empty until commits are selected.
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: root.clone(),
            icon: crate::log_view::commit_file_icon,
            inclusion: None,
            // `ChangesBrowserBase` registers Show Diff's shortcut on itself.
            actions: &["Diff.ShowDiff", "Diff.ShowStandaloneDiff"],
            opens: true,
        };
        let changes_tree = cx.new(|cx| ChangesTree::new(options, cx));
        changes_tree.update(cx, |tree, cx| tree.set_empty_text(Some("No commits selected".into()), cx));
        cx.subscribe(&changes_tree, |this: &mut Self, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open | ChangesTreeEvent::Perform(_) => this.show_diff(cx),
            ChangesTreeEvent::SelectionChanged { .. } => cx.notify(),
            ChangesTreeEvent::ContextMenu(position) => {
                show_browser_menu(|this| &mut this.menu, *position, !this.shown_changes.is_empty(), Self::show_diff, cx)
            }
            _ => {}
        })
        .detach();
        // `GitPushOptionsPanel`: the saved tag mode checks the box and picks the mode.
        let saved = jolt_settings::ProjectProperties::get(&root, TAG_MODE_KEY).and_then(|value| value.as_str().map(str::to_owned));
        let saved_index = saved.as_deref().and_then(|argument| TAG_MODES.iter().position(|(_, a)| *a == argument));
        let push_tags = saved_index.is_some();
        let tag_mode = cx.new(|cx| {
            let mut combo =
                ComboBox::new(TAG_MODES.iter().map(|(title, _)| SharedString::from(*title)).collect(), saved_index.unwrap_or(0), cx);
            combo.set_enabled(push_tags, cx);
            combo
        });
        let tag_mode_width = tag_mode.read(cx).preferred_width(window, cx);
        tag_mode.update(cx, |combo, _| combo.set_width(tag_mode_width));
        let root_for_settings = root.clone();
        let mut dialog = Self {
            repository,
            root,
            source,
            current_source,
            target,
            tracked,
            has_remotes: !remotes.is_empty(),
            remote_hash,
            commits: None,
            visible: VISIBLE_COMMITS,
            more_hovered: false,
            this: cx.weak_entity(),
            tree,
            changes_tree,
            changes_loading: cx.new(|cx| LoadingDecorator::new(LoadingPlace::Middle, cx).delay(DEFAULT_DELAY)),
            menu: ContextMenu::default(),
            commit_search_texts,
            commit_changes: HashMap::new(),
            shown_changes: Vec::new(),
            selection: 0,
            push_tags,
            tag_mode,
            tag_mode_width,
            protected: cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default().protected_branches,
            show_details: jolt_settings::ProjectProperties::get(&root_for_settings, SHOW_DETAILS_KEY)
                .and_then(|value| value.as_bool())
                .unwrap_or(true),
            details: None,
            details_refs: Default::default(),
            details_viewport: Rc::new(Cell::new((0., 0.))),
            details_scroll: ScrollHandle::new(),
        };
        dialog.rebuild(cx);
        // `PushController.highlightNodeOrFirst`: with no files preselected, the repository's row.
        dialog.tree.update(cx, |tree, cx| tree.select(Some(PushNode::Repository), cx));
        dialog.load_commits(cx);
        dialog
    }

    /// `PushLog.getPreferredFocusedComponent`: the tree.
    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        use gpui::Focusable as _;
        self.tree.focus_handle(cx)
    }

    /// The log and the options panel under it, edge to edge in the dialog.
    pub fn preferred_size(&self) -> Size<f32> {
        size(LOG_WIDTH, LOG_HEIGHT + OPTIONS_PANEL_HEIGHT)
    }

    /// The least size: the tree's scroll pane and the divider beside it (the changes have none), over the log's line
    /// and the options panel.
    pub fn minimum_size() -> Size<f32> {
        const LINE: f32 = 1.;
        let (width, height) = jolt_ui::scrollbar::scroll_pane_minimum_size(0., false);
        size(width + LINE, height + LINE + OPTIONS_PANEL_HEIGHT)
    }

    /// `PushController.isPushAllowed`: a target to push to, in a repository with commits.
    pub fn can_push(&self) -> bool {
        self.target.is_some() && self.source.is_some()
    }

    /// `ForcePushAction`: allowed unless the target branch is protected.
    pub fn can_force_push(&self) -> bool {
        self.can_push() && self.target.as_ref().is_some_and(|target| !target.is_protected(&self.protected))
    }

    /// The push the dialog sets up, with the tag mode saved for next time (`GitPusher.push`).
    pub fn request(&self, cx: &App) -> Option<PushRequest> {
        let (source, target) = (self.source.clone()?, self.target.clone()?);
        let tag_mode = self.push_tags.then(|| TAG_MODES[self.tag_mode.read(cx).selected()].1.to_owned());
        let saved = tag_mode.clone().map_or(serde_json::Value::Null, serde_json::Value::from);
        jolt_settings::ProjectProperties::set(&self.root, TAG_MODE_KEY, saved);
        Some(PushRequest {
            set_upstream: source.is_branch() && target.new_branch && !self.tracked,
            tracked_target: self.tracked && !target.new_branch,
            current_source: self.current_source,
            expected_hash: self.remote_hash.clone().unwrap_or_default(),
            source,
            target,
            tag_mode,
        })
    }

    /// `PushController.loadCommitsFromMap`: the outgoing commits, read in the background.
    fn load_commits(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(target)) = (self.source.clone(), self.target.clone()) else { return };
        // `PushLog.setBusyLoading`.
        self.tree.update(cx, |tree, cx| tree.set_busy(true, cx));
        let repository = self.repository.clone();
        let task = cx.background_spawn(async move {
            repository.outgoing_commits(
                &source.revision(),
                &format!("refs/remotes/{}", target.remote_branch()),
                &target.remote,
                target.new_branch,
            )
        });
        cx.spawn(async move |this, cx| {
            let commits = task.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                // `VcsShortCommitDetailsImpl.toString`: `toShortString` (8 characters) and the subject.
                *this.commit_search_texts.borrow_mut() = commits
                    .iter()
                    .map(|commit| format!("{}({})", commit.hash.chars().take(8).collect::<String>(), commit.subject))
                    .collect();
                this.commits = Some(commits);
                this.tree.update(cx, |tree, cx| tree.set_busy(false, cx));
                this.rebuild(cx);
                // The selected repository's row now stands for its commits.
                if this.tree.read(cx).selected() == Some(&PushNode::Repository) {
                    this.selection_changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The tree's rows: the repository, with its commits once loaded, up to the visible count and
    /// "..." for more (`PushController.addMoreCommitsNode`); a single repository is expanded, as it
    /// counts as checked.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut children: Vec<TreeNode<PushNode>> = Vec::new();
        if let Some(commits) = &self.commits {
            children.extend((0..commits.len().min(self.visible)).map(|index| TreeNode::leaf(PushNode::Commit(index))));
            if commits.len() > self.visible {
                children.push(TreeNode::leaf(PushNode::More));
            }
        }
        let root =
            if children.is_empty() { TreeNode::leaf(PushNode::Repository) } else { TreeNode::branch(PushNode::Repository, children) };
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(vec![root], cx);
            tree.set_expanded(PushNode::Repository, true, cx);
        });
        cx.notify();
    }

    /// The "..." row shows twice as many commits (`PushController.loadMore`).
    fn show_more(&mut self, cx: &mut Context<Self>) {
        self.visible *= 2;
        self.more_hovered = false;
        self.rebuild(cx);
        // `PushLog.setChildren`.
        if self.tree.read(cx).selected() == Some(&PushNode::Repository) {
            self.selection_changed(cx);
        }
    }

    fn hover_more(&mut self, over: bool, cx: &mut Context<Self>) {
        self.more_hovered = over;
        self.tree.update(cx, |_, cx| cx.notify());
    }

    /// `PushLog.onSelectionChanges`: the selected commits' changes, merged, in the browser; the
    /// repository row stands for its commits in the tree.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.selection += 1;
        let generation = self.selection;
        let commits = self.commits.clone().unwrap_or_default();
        // `collectSelectedCommitNodes`: the commits oldest first.
        let selected: Vec<Commit> = match self.tree.read(cx).selected() {
            Some(PushNode::Repository) => commits.iter().take(self.visible).rev().cloned().collect(),
            Some(PushNode::Commit(index)) => commits.get(*index).cloned().into_iter().collect(),
            _ => Vec::new(),
        };
        self.load_details(cx);
        if selected.is_empty() {
            self.show_changes(None, cx);
            self.changes_loading.update(cx, |loading, cx| loading.stop(cx));
            return;
        }
        // The changes shown stay until the others are there, and an empty tree says nothing meanwhile
        // (`AsyncChangesTree.isEmptyTextVisible`).
        self.changes_tree.update(cx, |tree, cx| tree.set_empty_text(None, cx));
        self.changes_loading.update(cx, |loading, cx| loading.start(cx));
        let missing: Vec<Commit> = selected.iter().filter(|commit| !self.commit_changes.contains_key(&commit.hash)).cloned().collect();
        let repository = self.repository.clone();
        let task = cx.background_spawn(async move {
            let read = |commit: &Commit| CommitChanges::read(&repository, &commit.hash, &commit.parents).unwrap_or_default().own;
            missing.into_iter().map(|commit| (read(&commit), commit.hash)).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            this.update(cx, |this, cx| {
                for (changes, hash) in loaded {
                    this.commit_changes.insert(hash, changes);
                }
                if this.selection != generation {
                    return;
                }
                let changes: Vec<LogChange> =
                    selected.iter().flat_map(|commit| this.commit_changes.get(&commit.hash).cloned().unwrap_or_default()).collect();
                let zipped = zip_changes(changes);
                this.show_changes(Some(zipped), cx);
                this.changes_loading.update(cx, |loading, cx| loading.stop(cx));
            })
            .ok();
        })
        .detach();
    }

    /// `PushLog.updateDetailsPanel`: the details of a single selected commit, else none.
    fn load_details(&mut self, cx: &mut Context<Self>) {
        let generation = self.selection;
        let commit = match self.tree.read(cx).selected() {
            Some(PushNode::Commit(index)) => self.commits.as_ref().and_then(|commits| commits.get(*index)).cloned(),
            _ => None,
        };
        self.details = None;
        let Some(commit) = commit else { return };
        let repository = self.repository.clone();
        let hash = commit.hash.clone();
        let task = cx.background_spawn(async move { repository.commit_details(&hash) });
        cx.spawn(async move |this, cx| {
            let Ok(git) = task.await else { return };
            this.update(cx, |this, cx| {
                if this.selection != generation {
                    return;
                }
                // `CommitPresentationUtil.buildPresentation` with no references: the message and
                // the hash and author only.
                let message = commit_details::MessageText::new(&git.message, &[], &Default::default(), &this.root, cx);
                this.details = Some(commit_details::Details {
                    message,
                    hash: commit.hash.clone(),
                    author: commit.author.clone(),
                    author_email: commit.author_email.clone(),
                    author_time: commit.author_time,
                    git,
                    branches: Vec::new(),
                    tags: Vec::new(),
                    containing: None,
                    containing_expanded: false,
                    signature: None,
                    containing_shown: false,
                });
                this.details_scroll.set_offset(gpui::point(px(0.), px(0.)));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `MyShowDetailsAction.setSelected`: saved for next time.
    fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.show_details = !self.show_details;
        jolt_settings::ProjectProperties::set(&self.root, SHOW_DETAILS_KEY, self.show_details.into());
        cx.notify();
    }

    /// The commit's details (`CommitDetailsPanel`, no references set) straight in a scroll pane's
    /// viewport, laid out for its width and stretched to its height.
    fn render_details(&self, details: &commit_details::Details, window: &Window, cx: &App) -> AnyElement {
        let measured = self.details_viewport.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                let viewport = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                if measured.get() != viewport {
                    measured.set(viewport);
                    jolt_ui::refresh_after_draw(window, cx);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let (width, height) = self.details_viewport.get();
        // Without hashes and prefixes its links are all addresses.
        let open: jolt_ui::documentation_pane::OpenLink = std::rc::Rc::new(|link, _, cx| cx.open_url(link));
        let (panel, _) =
            commit_details::render_in(details, &self.details_refs, width, Some(height), false, &self.details_scroll, &open, window, cx);
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("push-commit-details")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.details_scroll)
                    .child(panel),
            )
            .child(measure)
            .into_any_element()
    }

    /// `ShowDiffAction` in the changes browser (`ChangesBrowserBase.showDiff`): the selected changes, or all of them from the
    /// selected one on, in a diff window.
    fn show_diff(&mut self, cx: &mut Context<Self>) {
        let (chain, index) = {
            let (files, index) = self.changes_tree.read(cx).selection_or_all(cx);
            let changes: HashMap<PathBuf, &LogChange> = self.shown_changes.iter().map(|change| (change.as_change().path, change)).collect();
            let changes = files.into_iter().filter_map(|file| changes.get(&file.path));
            let request = |change: &&LogChange| ChangeRequest::compared(self.repository.root(), change);
            (changes.map(request).collect::<Vec<_>>(), index)
        };
        if !chain.is_empty() {
            crate::diff_window::open(chain, index, &self.root, cx.entity_id(), cx);
        }
    }

    /// Shows the selected commits' changes, or the browser's empty text without commits: "No commits selected", or "No
    /// differences" when they change nothing.
    fn show_changes(&mut self, changes: Option<Vec<LogChange>>, cx: &mut Context<Self>) {
        let empty: SharedString = if changes.is_some() { "No differences".into() } else { "No commits selected".into() };
        self.shown_changes = changes.unwrap_or_default();
        let shown: Vec<_> = self.shown_changes.iter().map(LogChange::as_change).collect();
        let build = move |place: &Place, grouping| stage_tree::commit_changes(&shown, place, grouping);
        self.changes_tree.update(cx, |tree, cx| {
            tree.set_nodes(Place::new(self.repository.root(), &self.root), build, cx);
            tree.expand_all(cx);
            tree.set_empty_text(Some(empty), cx);
        });
        cx.notify();
    }
    /// A row's icon and text, without its node's indent and the label of a new branch (`CustomRenderedTreeNode.render`).
    fn row_cell(&self, node: &PushNode, row_height: f32, selected: bool, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        let cell = ColoredCell::new(row_height).ipad(0., 0.);
        match node {
            PushNode::Repository => cell.ipad(REPOSITORY_IPAD, REPOSITORY_IPAD).append_all(self.repository_fragments(selected, theme)),
            PushNode::Commit(index) => {
                let commit = self.commits.as_ref().and_then(|commits| commits.get(*index));
                let text = commit.map(|commit| commit_fragments(&commit.subject, foreground, cx)).unwrap_or_default();
                cell.append_all(text)
            }
            // `PushController.addMoreCommitsNode`: a link to show more, which looks like one while selected or under the pointer.
            PushNode::More => {
                let is_active = selected || self.more_hovered;
                let (clicked, hovered) = (self.this.clone(), self.this.clone());
                let link = FragmentLink::new(move |_, cx| _ = clicked.update(cx, |this, cx| this.show_more(cx)))
                    .on_hover(move |over, _, cx| _ = hovered.update(cx, |this, cx| this.hover_more(over, cx)));
                let text = Fragment::new("...", link_color(is_active, theme)).underline(is_active).link(link);
                cell.append(Fragment::new(COMMIT_INDENT, foreground)).append(text)
            }
        }
    }

    /// How wide a row is with its indent (`getNodeDimensions`). That a node is at least as wide as the view, for the
    /// target's editor, changes nothing here.
    fn row_width(&self, row: &TreeRow<PushNode>, window: &Window, cx: &App) -> f32 {
        let label = match row.id {
            PushNode::Repository if self.is_new_branch() => ICON_TEXT_GAP + new_branch_label(false, cx).icon_size(window, cx).width,
            _ => 0.,
        };
        row_x(row.depth, cx.theme()) + self.row_cell(&row.id, 0., false, cx).preferred_width(window, cx) + label
    }

    /// Draws a row from what the dialog holds now: the hint shows it in a window of its own, which can't read the dialog.
    fn render_row(&self, row: &TreeRow<PushNode>, state: CellState, window: &Window, cx: &App) -> jolt_ui::tree::CellPainter {
        // `BasicTreeUI.getRowX` with the root hidden and no root handles: a level's indent for each
        // level below the top.
        let x = row_x(row.depth, cx.theme());
        let cell = self.row_cell(&row.id, state.row_height, state.selected, cx);
        if row.id != PushNode::Repository {
            return std::rc::Rc::new(move |_, _| div().size_full().pl(px(x)).child(cell.clone()).into_any_element());
        }
        let fragments = self.repository_fragments(state.selected, cx.theme());
        // The Define remote link's dialog (`GitDefineRemoteDialog`) isn't ported: the mark goes
        // over the link's own text.
        let define_remote = (self.target.is_none() && !self.has_remotes && jolt_ui::unported::enabled()).then(|| {
            let (link, before) = fragments.split_last().expect("the link fragment");
            let start = REPOSITORY_IPAD + TEXT_BORDER + fragments_width(before, window, cx);
            (start, fragments_width(std::slice::from_ref(link), window, cx))
        });
        // `doPaintIcon` with the icon on the right: after the text's end, a whole number (`doPaintText`), and the gap, at the left ipad.
        let text_end = (REPOSITORY_IPAD + TEXT_BORDER + fragments_width(&fragments, window, cx)).floor();
        let is_new_branch = self.is_new_branch();
        std::rc::Rc::new(move |window, cx| {
            let label = is_new_branch.then(|| {
                let icon = new_branch_label(state.selected, cx);
                let height = icon.icon_size(window, cx).height;
                div()
                    .absolute()
                    .left(px(text_end + ICON_TEXT_GAP + REPOSITORY_IPAD))
                    .top(px(((state.row_height - height) / 2.).floor()))
                    .child(icon)
            });
            let define_remote = define_remote.map(|(start, width)| {
                div().absolute().top_0().bottom_0().left(px(x + start)).w(px(width)).child(jolt_ui::unported::overlay())
            });
            div().relative().size_full().pl(px(x)).child(cell.clone()).children(label).children(define_remote).into_any_element()
        })
    }

    fn is_new_branch(&self) -> bool {
        self.target.as_ref().is_some_and(|target| target.new_branch)
    }

    /// `SingleRepositoryNode.render`: the source, the arrow, then the target panel's remote and
    /// branch as links (`GitPushTargetPanel.render`), with "New" at the right for a new branch.
    fn repository_fragments(&self, selected: bool, theme: &jolt_ui::Theme) -> Vec<Fragment> {
        let foreground = tree::foreground(theme);
        let link = link_color(selected, theme);
        let mut fragments = vec![
            Fragment::new(" ", foreground),
            Fragment::new(self.source.as_ref().map(PushSource::presentation).unwrap_or_default(), foreground),
            // `RepositoryWithBranchPanel.getArrow`: `UIUtil.rightArrow` between spaces.
            Fragment::new(" \u{2192} ", foreground),
        ];
        match &self.target {
            Some(target) => {
                fragments.push(Fragment::new(target.remote.clone(), link).underline(selected));
                fragments.push(Fragment::new(" : ", foreground));
                fragments.push(Fragment::new(target.branch.clone(), link).underline(selected));
            }
            // `GitPushTargetPanel`: "Define remote" without remotes, else the error.
            None if !self.has_remotes => fragments.push(Fragment::new("Define remote", link).underline(selected)),
            None => fragments.push(Fragment::new("Cannot push", theme.color_or("Label.errorForeground", 0xF57E84))),
        }
        fragments
    }

    /// The south panel's options (`createSouthOptionsPanel` with `GitPushOptionsPanel`): the check
    /// box, then the tag mode it enables.
    pub fn options_width(&self, window: &Window, cx: &App) -> f32 {
        OPTIONS_LEFT + CheckBox::width(PUSH_TAGS, window, cx) + TAGS_STRUT + self.tag_mode_width
    }

    pub fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let push_tags = CheckBox::new("push-tags", PUSH_TAGS, self.push_tags).on_toggle(move |checked, _, cx| {
            this.update(cx, |this, cx| {
                this.push_tags = checked;
                this.tag_mode.update(cx, |combo, cx| combo.set_enabled(checked, cx));
                cx.notify();
            })
            .ok();
        });
        let height = jolt_ui::button::height(cx);
        div()
            .flex_none()
            .h(px(height))
            .pl(px(OPTIONS_LEFT))
            .flex()
            // `FlowLayout`: in the middle of the row, to a whole pixel.
            .child(div().flex_none().pt(px(((height - CheckBox::height(1, cx)) / 2.).floor())).child(push_tags))
            .child(div().flex_none().w(px(TAGS_STRUT)))
            .child(div().flex_none().w(px(self.tag_mode_width)).child(self.tag_mode.clone()))
            .into_any_element()
    }

    /// `PushLogChangesBrowser`: its toolbar (Show Diff, Group By, Jump to Source, Show Details;
    /// Expand All and Collapse All at the right) over its tree.
    fn render_changes(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let (has_rows, change_selected) = {
            let tree = self.changes_tree.read(cx);
            (tree.has_rows(cx), !tree.selected_files(cx).is_empty())
        };
        let has_changes = !self.shown_changes.is_empty();
        let single_commit = matches!(self.tree.read(cx).selected(), Some(PushNode::Commit(_)));
        let expand = cx.weak_entity();
        let collapse = cx.weak_entity();
        let toggle = cx.weak_entity();
        let toolbar = ActionToolbar::new("push-changes-toolbar")
            .button(
                ActionButton::new("push-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!(change_selected || has_changes))
                    .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
            )
            .separator()
            .button(with_view_options(
                ActionButton::new("push-group-by", "expui/general/show.svg").action("ChangesView.GroupBy", None),
                &self.changes_tree,
            ))
            .button(
                ActionButton::new("push-edit-source", "expui/general/edit.svg")
                    .action("EditSource", None)
                    .disabled(!change_selected)
                    .unported(),
            )
            .separator()
            // `MyShowDetailsAction`: on by default (`PushSettings.SHOW_DETAILS_PANEL`), enabled for one
            // selected commit.
            .button(
                ActionButton::new("push-show-details", "expui/general/previewHorizontally.svg")
                    .help(jolt_ui::help_tooltip::HelpTooltip::new(
                        jolt_ui::popup_menu::ActionTexts::message("messages.DvcsBundle", "push.show.details", &[], cx).unwrap_or_default(),
                    ))
                    .pushed(self.show_details, jolt_ui::current_theme::action_button::pressed_background(theme), gpui::transparent_black())
                    .disabled(!single_commit)
                    .on_click(move |_, _, cx| {
                        toggle.update(cx, |this, cx| this.toggle_details(cx)).ok();
                    }),
            )
            .spacer()
            .button(ActionButton::new("push-expand", general::EXPAND_ALL).action("ExpandAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    expand.update(cx, |this, cx| this.changes_tree.update(cx, |tree, cx| tree.expand_all(cx))).ok();
                },
            ))
            .button(ActionButton::new("push-collapse", general::COLLAPSE_ALL).action("CollapseAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    collapse.update(cx, |this, cx| this.changes_tree.update(cx, |tree, cx| tree.collapse_all(cx))).ok();
                },
            ));
        // `hideViewerBorder`: the scroll pane keeps only its top line.
        let browser = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().border_t_1().border_color(border).child(self.changes_tree.clone()))
            .child(self.changes_loading.clone());
        // The details under the changes while they show for one commit.
        match self.details.as_ref().filter(|_| self.show_details && single_commit) {
            Some(details) => {
                Splitter::new("push-details-splitter", true, DETAILS_PROPORTION, browser, self.render_details(details, window, cx))
                    .into_any_element()
            }
            None => browser.into_any_element(),
        }
    }
}

impl Render for PushDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let changes = self.render_changes(window, cx);
        // `PushLog`: the splitter over a line at its bottom (`SideBorder.BOTTOM`), then the empty
        // options panel.
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().border_b_1().border_color(border).child(Splitter::new(
                "push-log-splitter",
                false,
                TREE_PROPORTION,
                self.tree.clone(),
                changes,
            )))
            .child(div().flex_none().h(px(OPTIONS_PANEL_HEIGHT)))
            .children(self.menu.render(window))
    }
}

/// The height of a row (`setRowHeight(0)`): the renderer's, its font's height or the icons' 16,
/// inside its 1 pixel border (`SimpleColoredComponent.computePreferredSize`).
fn row_height(cx: &App) -> f32 {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    (metrics.height as f32).max(jolt_ui::colored_text::ICON_SIZE) + 2. * TEXT_BORDER
}

/// A target panel link (`VcsLinkedTextComponent.render`): `LINK_ATTRIBUTES` in a selected row,
/// else `SYNTHETIC_ATTRIBUTES`.
fn link_color(selected: bool, theme: &jolt_ui::Theme) -> gpui::Hsla {
    if selected { theme.color_or("Link.activeForeground", 0x71A1FE) } else { jolt_ui::color_util::blue(theme) }
}

/// Where a row's node starts (`BasicTreeUI.getRowX`).
fn row_x(depth: usize, theme: &jolt_ui::Theme) -> f32 {
    depth.saturating_sub(1) as f32 * (tree::left_child_indent(theme) + tree::right_child_indent(theme)) as f32
}

/// `BranchLabels`' mark of a branch the push creates: `RelativeFont.TINY.small()`, three steps smaller than the tree's font.
fn new_branch_label(selected: bool, cx: &App) -> TextIcon {
    let theme = cx.theme();
    let size = jolt_ui::fonts::relative_size(theme.ui_font_size, -3);
    let (foreground, background) = if selected {
        let selection = theme.color_or("Tree.selectionForeground", 0xD1D3D9);
        (selection, selection.opacity(if theme.is_dark() { 30. } else { 20. } / 255.))
    } else if theme.is_dark() {
        (gpui::rgb(0x6BA65D).into(), gpui::rgb(0x313B32).into())
    } else {
        (gpui::rgb(0x00B53D).into(), gpui::rgb(0xEBFCF1).into())
    };
    TextIcon::new("New", size, foreground, background).insets(LABEL_INSETS).round(LABEL_ROUND)
}

/// `CommitNode.render`: three spaces and the subject, whose addresses are links (`IssueLinkRenderer`).
fn commit_fragments(subject: &str, foreground: gpui::Hsla, cx: &App) -> Vec<Fragment> {
    let link_color = cx.theme().color_or("Link.activeForeground", 0x71A1FE);
    let mut fragments = vec![Fragment::new(COMMIT_INDENT, foreground)];
    let mut at = 0;
    for (range, address) in crate::commit_links::subject_links(subject, &[]) {
        fragments.push(Fragment::new(subject[at..range.start].to_owned(), foreground));
        at = range.end;
        let link = FragmentLink::new(move |_, cx| cx.open_url(&address));
        fragments.push(Fragment::new(subject[range].to_owned(), link_color).underline(true).link(link));
    }
    fragments.push(Fragment::new(subject[at..].to_owned(), foreground));
    fragments.retain(|fragment| !fragment.text.is_empty());
    fragments
}

/// `CommitNode.getTooltip`, and how to see more under it.
fn commit_tooltip(commit: &Commit, cx: &App) -> SharedString {
    let text = |key: &str, args: &[&str]| crate::main_menu::message("messages.DvcsBundle", key, args, cx);
    let date = jolt_ui::date_format::pretty_date(commit.author_time, &chrono::Local::now()) + " ";
    let author = crate::log_filters::user_name(&commit.author, &commit.author_email);
    let hash = crate::change_diff::short_hash(&commit.hash);
    let message = jolt_editor::with_links(&commit.message);
    let about = text("push.commit.node.tooltip.0.hash.1.date.2.author.3.message", &[&hash, &date, &author, &message]);
    format!("{about}<p style='font-style:italic;color:gray;'>{}</p>", text("push.select.all.commit.details", &[])).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn addresses_in_a_commit_are_links(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            let parts = |subject: &str| {
                let fragments = commit_fragments(subject, gpui::black(), cx).into_iter();
                fragments.map(|part| (part.text.to_string(), part.link.is_some())).collect::<Vec<_>>()
            };
            let part = |text: &str, is_link: bool| (text.to_owned(), is_link);
            assert_eq!(parts("Fix it"), [part("   ", false), part("Fix it", false)]);
            let expected = [part("   ", false), part("See ", false), part("https://example.org/a", true), part(" too", false)];
            assert_eq!(parts("See https://example.org/a too"), expected);
        });
    }

    #[test]
    fn a_commit_is_pushed_to_the_branch_of_its_name() {
        let remote = |name: &str| Ref { name: name.into(), kind: RefKind::RemoteBranch, target: String::new(), upstream: None };
        let refs = [remote("origin/fix"), remote("origin/detached")];
        let remotes = ["origin".to_owned()];
        let target = |source: PushSource, current: Option<&str>| {
            let target = PushTarget::default_for(&source, current, &refs, &remotes).expect("a target");
            (target.branch, target.new_branch)
        };
        let commit = |branch: &str| PushSource::Revision { branch: branch.into(), hash: "a".into() };
        assert_eq!(target(commit("fix"), Some("main")), ("fix".to_owned(), false));
        assert_eq!(target(commit("new"), Some("main")), ("new".to_owned(), true));
        // A commit of no branch goes to the current one's, or to a new one where none is checked out.
        assert_eq!(target(PushSource::Detached("a".into()), Some("fix")), ("fix".to_owned(), false));
        assert_eq!(target(PushSource::Detached("a".into()), None), ("detached2".to_owned(), true));
    }

    #[test]
    fn default_target_prefers_the_tracked_branch() {
        let local = |name: &str, upstream: Option<(&str, &str)>| Ref {
            name: name.into(),
            kind: RefKind::LocalBranch,
            target: String::new(),
            upstream: upstream.map(|(r, u)| (r.into(), u.into())),
        };
        let remote = |name: &str| Ref { name: name.into(), kind: RefKind::RemoteBranch, target: String::new(), upstream: None };
        let refs = vec![local("main", Some(("origin", "origin/trunk"))), local("x", None), remote("origin/x")];
        let remotes = vec!["upstream".to_owned(), "origin".to_owned()];
        let branch = |name: &str| PushSource::Branch(name.into());
        let tracked = PushTarget::default_for(&branch("main"), None, &refs, &remotes).unwrap();
        assert_eq!((tracked.remote.as_str(), tracked.branch.as_str(), tracked.new_branch), ("origin", "trunk", false));
        let existing = PushTarget::default_for(&branch("x"), None, &refs, &remotes).unwrap();
        assert!(!existing.new_branch);
        let new = PushTarget::default_for(&branch("y"), None, &refs, &remotes).unwrap();
        assert!(new.new_branch && new.remote == "origin");
        assert!(!tracked.is_protected("master;main"));
        assert!(PushTarget { remote: "o".into(), branch: "main".into(), new_branch: false }.is_protected("master;main"));
        assert!(PushTarget { remote: "o".into(), branch: "release-1".into(), new_branch: false }.is_protected("release-.*"));
    }
}
